use crate::cdp::{CdpError, CdpTransport};
use crate::playbook::{HealedSelector, Playbook, PlaybookResult, PlaybookStep, SelectorTarget};
use crate::pruner::{diff_delta, prune_ax_tree, PrunedSnapshot};
use std::collections::BTreeMap;
use std::time::Instant;
use tracing::{debug, warn};

/// Default maximum retry attempts per playbook step.
pub const DEFAULT_MAX_RETRIES: usize = 3;

/// Default wait timeout in milliseconds for `wait_idle` / `wait_for`.
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5_000;

/// Executes typed JSON Playbooks against any `CdpTransport` with retries,
/// fallback selector cascades, compact success output, and pruned delta snapshots on failure.
#[derive(Debug, Clone)]
pub struct PlaybookRunner {
    pub max_retries: usize,
    pub default_wait_timeout_ms: u64,
}

impl Default for PlaybookRunner {
    fn default() -> Self {
        Self {
            max_retries: DEFAULT_MAX_RETRIES,
            default_wait_timeout_ms: DEFAULT_WAIT_TIMEOUT_MS,
        }
    }
}

impl PlaybookRunner {
    pub fn new(max_retries: usize, default_wait_timeout_ms: u64) -> Self {
        Self {
            max_retries: max_retries.max(1),
            default_wait_timeout_ms,
        }
    }

    /// Execute a playbook in a single call.
    pub fn execute<T: CdpTransport>(
        &self,
        transport: &mut T,
        playbook: &Playbook,
        max_snapshot_tokens: usize,
    ) -> PlaybookResult {
        let start = Instant::now();
        let retries_per_step = playbook
            .max_retries_per_step
            .unwrap_or(self.max_retries)
            .max(1);

        let before_snapshot = capture_snapshot(transport, max_snapshot_tokens);
        let mut extracted = BTreeMap::new();
        let mut healed_selectors = Vec::new();
        let mut steps_run = 0usize;

        for (step_idx, step) in playbook.steps.iter().enumerate() {
            debug!(
                playbook = %playbook.name,
                step = step_idx,
                action = step.action_name(),
                "executing playbook step"
            );

            let step_outcome = self.execute_step_with_retries(
                transport,
                step_idx,
                step,
                retries_per_step,
                &mut extracted,
                &mut healed_selectors,
            );

            match step_outcome {
                Ok(()) => {
                    steps_run += 1;
                }
                Err(err) => {
                    warn!(
                        playbook = %playbook.name,
                        step = step_idx,
                        action = step.action_name(),
                        error = %err,
                        "playbook step failed"
                    );
                    let delta = build_failure_delta(
                        before_snapshot.as_ref(),
                        transport,
                        max_snapshot_tokens,
                    );
                    return PlaybookResult {
                        ok: false,
                        extracted,
                        steps_run,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        failed_step: Some(step_idx),
                        reason: Some(err.to_string()),
                        delta_snapshot: Some(delta),
                        healed_selectors,
                    };
                }
            }
        }

        PlaybookResult {
            ok: true,
            extracted,
            steps_run,
            elapsed_ms: start.elapsed().as_millis() as u64,
            failed_step: None,
            reason: None,
            delta_snapshot: None,
            healed_selectors,
        }
    }

    fn execute_step_with_retries<T: CdpTransport>(
        &self,
        transport: &mut T,
        step_idx: usize,
        step: &PlaybookStep,
        max_attempts: usize,
        extracted: &mut BTreeMap<String, serde_json::Value>,
        healed_selectors: &mut Vec<HealedSelector>,
    ) -> Result<(), CdpError> {
        let mut last_err = None;

        for attempt in 1..=max_attempts {
            let res = match step {
                PlaybookStep::Navigate { url } => transport.navigate(url),
                PlaybookStep::WaitIdle { timeout_ms } => {
                    transport.wait_idle(timeout_ms.unwrap_or(self.default_wait_timeout_ms))
                }
                PlaybookStep::Fill { target, value } => try_with_cascade(
                    step_idx,
                    target,
                    healed_selectors,
                    |cand| transport.fill(cand, value),
                ),
                PlaybookStep::Select { target, value } => try_with_cascade(
                    step_idx,
                    target,
                    healed_selectors,
                    |cand| transport.select(cand, value),
                ),
                PlaybookStep::Click { target } => {
                    try_with_cascade(step_idx, target, healed_selectors, |cand| {
                        transport.click(cand)
                    })
                }
                PlaybookStep::WaitFor { target, timeout_ms } => {
                    let t = timeout_ms.unwrap_or(self.default_wait_timeout_ms);
                    try_with_cascade(step_idx, target, healed_selectors, |cand| {
                        transport.wait_for(cand, t)
                    })
                }
                PlaybookStep::ExtractTable {
                    target,
                    as_key,
                    max_rows,
                } => {
                    let mut out_val = None;
                    let res = try_with_cascade(step_idx, target, healed_selectors, |cand| {
                        let val = transport.extract_table(cand, *max_rows)?;
                        out_val = Some(val);
                        Ok(())
                    });
                    if res.is_ok() {
                        if let Some(val) = out_val {
                            let key = as_key
                                .clone()
                                .unwrap_or_else(|| format!("table_{step_idx}"));
                            extracted.insert(key, val);
                        }
                    }
                    res
                }
            };

            match res {
                Ok(()) => return Ok(()),
                Err(err) => {
                    debug!(
                        step = step_idx,
                        attempt,
                        max_attempts,
                        error = %err,
                        "retrying playbook step"
                    );
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| CdpError::ActionFailed("step failed".to_string())))
    }
}

fn try_with_cascade<F>(
    step_index: usize,
    target: &SelectorTarget,
    healed_selectors: &mut Vec<HealedSelector>,
    mut action: F,
) -> Result<(), CdpError>
where
    F: FnMut(&SelectorTarget) -> Result<(), CdpError>,
{
    let candidates = target.candidate_selectors();
    if candidates.is_empty() {
        return Err(CdpError::ElementNotFound("<empty-selector>".to_string()));
    }

    let primary = &candidates[0];
    let mut last_err = None;

    for (idx, candidate) in candidates.iter().enumerate() {
        match action(candidate) {
            Ok(()) => {
                if idx > 0 {
                    healed_selectors.push(HealedSelector {
                        step_index,
                        failed_primary: primary.clone(),
                        working_selector: candidate.clone(),
                    });
                }
                return Ok(());
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| CdpError::ElementNotFound(target.summary())))
}

fn capture_snapshot<T: CdpTransport>(
    transport: &T,
    max_snapshot_tokens: usize,
) -> Option<PrunedSnapshot> {
    let nodes = transport.get_ax_tree().ok()?;
    let url = transport.current_url();
    let title = transport.current_title();
    Some(prune_ax_tree(
        &nodes,
        url.as_deref(),
        title.as_deref(),
        max_snapshot_tokens,
    ))
}

fn build_failure_delta<T: CdpTransport>(
    before: Option<&PrunedSnapshot>,
    transport: &T,
    max_snapshot_tokens: usize,
) -> String {
    let Some(after) = capture_snapshot(transport, max_snapshot_tokens) else {
        return String::new();
    };
    match before {
        Some(prev) => diff_delta(prev, &after, max_snapshot_tokens),
        None => after.text,
    }
}
