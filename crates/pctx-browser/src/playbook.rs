use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Target element selector supporting resilient fallback cascades:
/// `role` + `name` -> `data_testid` -> `aria_label` -> `css` -> `mark_id` -> explicit `fallbacks`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_testid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aria_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<SelectorTarget>,
}

impl SelectorTarget {
    pub fn by_role_name(role: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            role: Some(role.into()),
            name: Some(name.into()),
            ..Default::default()
        }
    }

    pub fn by_testid(testid: impl Into<String>) -> Self {
        Self {
            data_testid: Some(testid.into()),
            ..Default::default()
        }
    }

    pub fn by_aria_label(label: impl Into<String>) -> Self {
        Self {
            aria_label: Some(label.into()),
            ..Default::default()
        }
    }

    pub fn by_css(css: impl Into<String>) -> Self {
        Self {
            css: Some(css.into()),
            ..Default::default()
        }
    }

    pub fn by_mark_id(mark_id: u32) -> Self {
        Self {
            mark_id: Some(mark_id),
            ..Default::default()
        }
    }

    pub fn with_fallback(mut self, fallback: SelectorTarget) -> Self {
        self.fallbacks.push(fallback);
        self
    }

    /// Returns true if this selector has no locator fields set at all.
    pub fn is_empty(&self) -> bool {
        self.role.is_none()
            && self.name.is_none()
            && self.data_testid.is_none()
            && self.aria_label.is_none()
            && self.css.is_none()
            && self.mark_id.is_none()
    }

    /// Produce a human-readable compact summary of the primary selector strategy.
    pub fn summary(&self) -> String {
        if let (Some(role), Some(name)) = (&self.role, &self.name) {
            return format!("role={role} name=\"{name}\"");
        }
        if let Some(role) = &self.role {
            return format!("role={role}");
        }
        if let Some(testid) = &self.data_testid {
            return format!("data-testid=\"{testid}\"");
        }
        if let Some(label) = &self.aria_label {
            return format!("aria-label=\"{label}\"");
        }
        if let Some(css) = &self.css {
            return format!("css=\"{css}\"");
        }
        if let Some(mark_id) = self.mark_id {
            return format!("#{mark_id}");
        }
        if let Some(name) = &self.name {
            return format!("name=\"{name}\"");
        }
        "<empty-selector>".to_string()
    }

    /// Expand this target into an ordered, deduplicated cascade of single-strategy selectors:
    /// `role+name` -> `data_testid` -> `aria_label` -> `css` -> `mark_id` -> explicit `fallbacks`.
    pub fn candidate_selectors(&self) -> Vec<SelectorTarget> {
        let mut out = Vec::new();

        if self.role.is_some() || self.name.is_some() {
            out.push(SelectorTarget {
                role: self.role.clone(),
                name: self.name.clone(),
                ..Default::default()
            });
        }
        if let Some(testid) = &self.data_testid {
            out.push(SelectorTarget::by_testid(testid.clone()));
        }
        if let Some(label) = &self.aria_label {
            out.push(SelectorTarget::by_aria_label(label.clone()));
        }
        if let Some(css) = &self.css {
            out.push(SelectorTarget::by_css(css.clone()));
        }
        if let Some(mark_id) = self.mark_id {
            out.push(SelectorTarget::by_mark_id(mark_id));
        }
        for fb in &self.fallbacks {
            for candidate in fb.candidate_selectors() {
                if !out.contains(&candidate) {
                    out.push(candidate);
                }
            }
        }
        out
    }

    /// Promote `winner` to become the primary selector, demoting the previous primary into `fallbacks`.
    pub fn promote_selector(&mut self, winner: &SelectorTarget) -> bool {
        let previous_candidates = self.candidate_selectors();
        let winner_summary = winner.summary();
        if let Some(first) = previous_candidates.first() {
            if first.summary() == winner_summary {
                return false;
            }
        }

        let mut remaining_fallbacks = Vec::new();
        for c in previous_candidates {
            if c.summary() != winner_summary && !remaining_fallbacks.contains(&c) {
                remaining_fallbacks.push(c);
            }
        }

        self.role = winner.role.clone();
        self.name = winner.name.clone();
        self.data_testid = winner.data_testid.clone();
        self.aria_label = winner.aria_label.clone();
        self.css = winner.css.clone();
        self.mark_id = winner.mark_id;
        self.fallbacks = remaining_fallbacks;
        true
    }
}

/// Typed declarative step within a browser Playbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PlaybookStep {
    WaitIdle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    Fill {
        target: SelectorTarget,
        value: String,
    },
    Select {
        target: SelectorTarget,
        value: String,
    },
    Click {
        target: SelectorTarget,
    },
    WaitFor {
        target: SelectorTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    ExtractTable {
        target: SelectorTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_rows: Option<usize>,
    },
    Navigate {
        url: String,
    },
}

impl PlaybookStep {
    pub fn action_name(&self) -> &'static str {
        match self {
            PlaybookStep::WaitIdle { .. } => "wait_idle",
            PlaybookStep::Fill { .. } => "fill",
            PlaybookStep::Select { .. } => "select",
            PlaybookStep::Click { .. } => "click",
            PlaybookStep::WaitFor { .. } => "wait_for",
            PlaybookStep::ExtractTable { .. } => "extract_table",
            PlaybookStep::Navigate { .. } => "navigate",
        }
    }

    pub fn target_mut(&mut self) -> Option<&mut SelectorTarget> {
        match self {
            PlaybookStep::Fill { target, .. }
            | PlaybookStep::Select { target, .. }
            | PlaybookStep::Click { target }
            | PlaybookStep::WaitFor { target, .. }
            | PlaybookStep::ExtractTable { target, .. } => Some(target),
            PlaybookStep::WaitIdle { .. } | PlaybookStep::Navigate { .. } => None,
        }
    }
}

/// Complete typed JSON Playbook executed in a single runner call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playbook {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_pattern: Option<String>,
    pub steps: Vec<PlaybookStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries_per_step: Option<usize>,
}

/// Records a fallback selector that succeeded after the primary selector failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealedSelector {
    pub step_index: usize,
    pub failed_primary: SelectorTarget,
    pub working_selector: SelectorTarget,
}

/// Compact result returned by `PlaybookRunner::execute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybookResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extracted: BTreeMap<String, serde_json::Value>,
    pub steps_run: usize,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub healed_selectors: Vec<HealedSelector>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_cascade_order_is_deterministic() {
        let target = SelectorTarget {
            role: Some("button".into()),
            name: Some("Submit".into()),
            data_testid: Some("submit-btn".into()),
            aria_label: Some("Submit Form".into()),
            css: Some("#submit".into()),
            mark_id: Some(7),
            fallbacks: vec![SelectorTarget::by_css(".primary-action")],
        };

        let cascade: Vec<String> = target
            .candidate_selectors()
            .into_iter()
            .map(|s| s.summary())
            .collect();

        assert_eq!(
            cascade,
            vec![
                "role=button name=\"Submit\"",
                "data-testid=\"submit-btn\"",
                "aria-label=\"Submit Form\"",
                "css=\"#submit\"",
                "#7",
                "css=\".primary-action\"",
            ]
        );
    }

    #[test]
    fn playbook_json_roundtrip() {
        let pb = Playbook {
            name: "login".into(),
            description: Some("Sign in flow".into()),
            url_pattern: Some("https://app.test/*".into()),
            steps: vec![
                PlaybookStep::Navigate {
                    url: "https://app.test/login".into(),
                },
                PlaybookStep::WaitIdle {
                    timeout_ms: Some(1000),
                },
                PlaybookStep::Fill {
                    target: SelectorTarget::by_role_name("textbox", "Email"),
                    value: "user@example.com".into(),
                },
                PlaybookStep::Click {
                    target: SelectorTarget::by_testid("login-submit"),
                },
            ],
            max_retries_per_step: Some(3),
        };

        let json = serde_json::to_string(&pb).unwrap();
        let decoded: Playbook = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, pb);
    }
}
