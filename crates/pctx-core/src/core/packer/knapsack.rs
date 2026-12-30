use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

use crate::core::ports::Tokenizer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Immutable = 0,
    SemiStable = 1,
    Active = 2,
    Volatile = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DegradationLevel {
    FullFile,
    AstSkeleton,
    SymbolSummary,
    Omit,
}

#[derive(Debug, Clone)]
pub struct ContextCandidate {
    pub id: String,
    pub path: String,
    pub tier: Tier,
    pub relevance: f64,
    pub age_turns: usize,
    pub is_active: bool,
    pub dependencies: Vec<String>,
    pub full_content: String,
    pub skeleton_content: Option<String>,
    pub symbol_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectedUnit {
    pub id: String,
    pub path: String,
    pub tier: Tier,
    pub level: DegradationLevel,
    pub tokens: usize,
    pub density: f64,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackerConfig {
    /// Age decay constant mu in exp(-mu * age).
    pub mu: f64,
    /// Token length penalty exponent beta.
    pub beta: f64,
}

impl Default for PackerConfig {
    fn default() -> Self {
        Self {
            mu: 0.15,
            beta: 0.8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContextPacker {
    config: PackerConfig,
}

impl ContextPacker {
    pub fn new(config: PackerConfig) -> Self {
        Self { config }
    }

    #[inline]
    pub fn density(&self, relevance: f64, age_turns: usize, tokens: usize) -> f64 {
        let num = relevance.max(0.0) * (-self.config.mu * age_turns as f64).exp();
        let den = (tokens.max(1) as f64).powf(self.config.beta);
        num / den
    }

    /// Selects and degrades candidates under strict `budget_tokens`, preserving
    /// dependency closure (at least AstSkeleton or SymbolSummary) for active files.
    pub fn pack(
        &self,
        candidates: &[ContextCandidate],
        budget_tokens: usize,
        tokenizer: &dyn Tokenizer,
    ) -> Vec<SelectedUnit> {
        let mut active_deps: FxHashSet<&str> = FxHashSet::default();
        for c in candidates {
            if c.is_active {
                for dep in &c.dependencies {
                    active_deps.insert(dep.as_str());
                }
            }
        }

        // Score each candidate by its best available representation density.
        let mut ordered: Vec<(usize, f64, bool)> = candidates
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let is_dep =
                    active_deps.contains(c.id.as_str()) || active_deps.contains(c.path.as_str());
                let base_tokens = tokenizer.count_tokens(&c.full_content);
                let boost = if c.is_active {
                    1000.0
                } else if is_dep {
                    100.0
                } else {
                    1.0
                };
                let d = self.density(c.relevance * boost, c.age_turns, base_tokens);
                (idx, d, is_dep)
            })
            .collect();

        ordered.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| candidates[a.0].path.cmp(&candidates[b.0].path))
        });

        let mut used_tokens = 0usize;
        let mut selected = Vec::new();

        for (idx, density, is_dep) in ordered {
            if used_tokens >= budget_tokens {
                break;
            }
            let c = &candidates[idx];
            let remaining = budget_tokens.saturating_sub(used_tokens);

            // Active files try FullFile first; dependencies prefer AstSkeleton first;
            // others try FullFile -> AstSkeleton -> SymbolSummary.
            let mut chain: Vec<(DegradationLevel, &str)> = Vec::with_capacity(3);
            if c.is_active || !is_dep {
                chain.push((DegradationLevel::FullFile, c.full_content.as_str()));
            }
            if let Some(skel) = c.skeleton_content.as_deref() {
                chain.push((DegradationLevel::AstSkeleton, skel));
            }
            if !c.symbol_summary.is_empty() {
                chain.push((DegradationLevel::SymbolSummary, c.symbol_summary.as_str()));
            }

            for (level, text) in chain {
                let tok = tokenizer.count_tokens(text);
                if tok <= remaining {
                    used_tokens += tok;
                    selected.push(SelectedUnit {
                        id: c.id.clone(),
                        path: c.path.clone(),
                        tier: c.tier,
                        level,
                        tokens: tok,
                        density,
                        content: text.to_string(),
                    });
                    break;
                }
            }
        }

        selected
    }
}
