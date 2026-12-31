use crate::playbook::{HealedSelector, Playbook, PlaybookResult, PlaybookStep, SelectorTarget};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors when serializing, loading, or auto-healing a `BrowserRecipe`.
#[derive(Debug, Error)]
pub enum RecipeError {
    #[error("recipe JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("step index {0} out of bounds")]
    StepOutOfBounds(usize),
}

/// Persistent reusable browser workflow with selector fallback tracking and auto-heal promotion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserRecipe {
    pub name: String,
    pub url_pattern: String,
    pub steps_json: String,
    pub fallbacks_json: String,
    pub success_count: u64,
    pub fail_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
}

impl BrowserRecipe {
    pub fn new(
        name: impl Into<String>,
        url_pattern: impl Into<String>,
        steps_json: impl Into<String>,
        fallbacks_json: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            url_pattern: url_pattern.into(),
            steps_json: steps_json.into(),
            fallbacks_json: fallbacks_json.into(),
            success_count: 0,
            fail_count: 0,
            last_used_at: None,
        }
    }

    /// Build a `BrowserRecipe` from a typed `Playbook`.
    pub fn from_playbook(playbook: &Playbook) -> Result<Self, RecipeError> {
        let steps_json = serde_json::to_string(&playbook.steps)?;
        let fallbacks: Vec<Vec<SelectorTarget>> = playbook
            .steps
            .iter()
            .map(|step| match step {
                PlaybookStep::Fill { target, .. }
                | PlaybookStep::Select { target, .. }
                | PlaybookStep::Click { target }
                | PlaybookStep::WaitFor { target, .. }
                | PlaybookStep::ExtractTable { target, .. } => target.candidate_selectors(),
                PlaybookStep::WaitIdle { .. } | PlaybookStep::Navigate { .. } => Vec::new(),
            })
            .collect();
        let fallbacks_json = serde_json::to_string(&fallbacks)?;

        Ok(Self {
            name: playbook.name.clone(),
            url_pattern: playbook.url_pattern.clone().unwrap_or_default(),
            steps_json,
            fallbacks_json,
            success_count: 0,
            fail_count: 0,
            last_used_at: None,
        })
    }

    /// Deserialize the recipe's steps back into a typed `Playbook`.
    pub fn to_playbook(&self) -> Result<Playbook, RecipeError> {
        let steps: Vec<PlaybookStep> = serde_json::from_str(&self.steps_json)?;
        let url_pattern = if self.url_pattern.trim().is_empty() {
            None
        } else {
            Some(self.url_pattern.clone())
        };
        Ok(Playbook {
            name: self.name.clone(),
            description: None,
            url_pattern,
            steps,
            max_retries_per_step: None,
        })
    }

    pub fn record_success(&mut self, timestamp: impl Into<String>) {
        self.success_count += 1;
        self.last_used_at = Some(timestamp.into());
    }

    pub fn record_failure(&mut self, timestamp: impl Into<String>) {
        self.fail_count += 1;
        self.last_used_at = Some(timestamp.into());
    }

    /// Auto-heal selector promotion: for every step where a fallback selector succeeded,
    /// promote the winning fallback to become the step's primary selector and demote the
    /// old primary into its `fallbacks` list. Returns the number of steps promoted.
    pub fn apply_healed_selectors(
        &mut self,
        healed: &[HealedSelector],
    ) -> Result<usize, RecipeError> {
        if healed.is_empty() {
            return Ok(0);
        }

        let mut steps: Vec<PlaybookStep> = serde_json::from_str(&self.steps_json)?;
        let mut promoted = 0usize;

        for event in healed {
            let step = steps
                .get_mut(event.step_index)
                .ok_or(RecipeError::StepOutOfBounds(event.step_index))?;
            if let Some(target) = step.target_mut() {
                if target.promote_selector(&event.working_selector) {
                    promoted += 1;
                }
            }
        }

        if promoted > 0 {
            self.steps_json = serde_json::to_string(&steps)?;
            let fallbacks: Vec<Vec<SelectorTarget>> = steps
                .iter()
                .map(|step| match step {
                    PlaybookStep::Fill { target, .. }
                    | PlaybookStep::Select { target, .. }
                    | PlaybookStep::Click { target }
                    | PlaybookStep::WaitFor { target, .. }
                    | PlaybookStep::ExtractTable { target, .. } => target.candidate_selectors(),
                    PlaybookStep::WaitIdle { .. } | PlaybookStep::Navigate { .. } => Vec::new(),
                })
                .collect();
            self.fallbacks_json = serde_json::to_string(&fallbacks)?;
        }

        Ok(promoted)
    }

    /// Update counters, `last_used_at`, and auto-heal any selectors that fell back during execution.
    pub fn record_result(
        &mut self,
        result: &PlaybookResult,
        timestamp: impl Into<String>,
    ) -> Result<usize, RecipeError> {
        if result.ok {
            self.record_success(timestamp);
        } else {
            self.record_failure(timestamp);
        }
        self.apply_healed_selectors(&result.healed_selectors)
    }
}
