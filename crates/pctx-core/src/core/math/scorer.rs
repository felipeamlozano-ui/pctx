use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use super::config::ScorerConfig;
use super::simhash::{hamming_distance, simhash64};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBlock {
    pub id: String,
    /// Normalized position u_i in [0, 1] within the prompt window.
    pub norm_pos: f64,
    /// Token cost tau_i.
    pub tokens: usize,
    /// Whether this block belongs to the active task.
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnTelemetry {
    pub turn: usize,
    pub t_used: usize,
    pub t_stale: usize,
    #[serde(default)]
    pub active_blocks: Vec<ContextBlock>,
    #[serde(default)]
    pub active_files: Vec<String>,
    #[serde(default)]
    pub ast_symbols: Vec<String>,
    #[serde(default)]
    pub lexical_terms: Vec<String>,
    #[serde(default)]
    pub diagnostics: Vec<String>,
    #[serde(default)]
    pub edited_ranges: Vec<(String, usize, usize)>,
    #[serde(default)]
    pub is_short_corrective: bool,
    #[serde(default = "default_fidelity")]
    pub handoff_fidelity: f64,
}

fn default_fidelity() -> f64 {
    0.9
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DominantFactor {
    TokenSaturation,
    AttentionDilution,
    SemanticDrift,
    ErrorPoisoning,
    NoiseRatio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthBreakdown {
    pub turn: usize,
    pub p_tok: f64,
    pub p_mid: f64,
    pub d_drift: f64,
    pub r_poison: f64,
    pub phi_noise: f64,
    pub risk_h: f64,
    pub health_score: f64,
    pub dominant_factor: DominantFactor,
}

#[derive(Debug, Clone)]
pub struct ContextScorer {
    config: ScorerConfig,
}

impl ContextScorer {
    pub fn new(config: ScorerConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ScorerConfig {
        &self.config
    }

    /// Non-linear effective window saturation P_tok(t) in [0, 1).
    pub fn p_tok(&self, t_used: usize) -> f64 {
        let ratio = (t_used as f64 / self.config.t_eff.max(1.0)).max(0.0);
        let raw = 1.0 - (-self.config.lambda * ratio.powf(self.config.p_exp)).exp();
        raw.clamp(0.0, 1.0 - 1e-12)
    }

    /// Lost-in-the-middle attention dilution P_mid(t) in [0, 1].
    pub fn p_mid(&self, blocks: &[ContextBlock]) -> f64 {
        let kappa = self.config.kappa.clamp(0.0, 0.7);
        let mut weighted_loss = 0.0;
        let mut total_tokens = 0.0;
        for b in blocks {
            if !b.active || b.tokens == 0 {
                continue;
            }
            let u = b.norm_pos.clamp(0.0, 1.0);
            let a = 1.0 - 4.0 * kappa * u * (1.0 - u);
            let tau = b.tokens as f64;
            weighted_loss += tau * (1.0 - a);
            total_tokens += tau;
        }
        if total_tokens == 0.0 {
            0.0
        } else {
            (weighted_loss / (total_tokens + self.config.epsilon)).clamp(0.0, 1.0)
        }
    }

    /// Semantic and structural drift D_drift(t) in [0, 1] without GPU embeddings.
    pub fn d_drift(&self, history: &[TurnTelemetry]) -> f64 {
        let n = history.len();
        if n <= self.config.k0_anchor_turns {
            return 0.0;
        }

        let anchor = &history[..self.config.k0_anchor_turns];
        let recent_start = n.saturating_sub(self.config.w_recent_turns);
        let recent = &history[recent_start..];

        let jsd = self.sparse_jsd(anchor, recent);

        let mut f_anchor: FxHashSet<&str> = FxHashSet::default();
        for t in anchor {
            for f in &t.active_files {
                f_anchor.insert(f.as_str());
            }
        }
        let mut f_recent: FxHashSet<&str> = FxHashSet::default();
        for t in recent {
            for f in &t.active_files {
                f_recent.insert(f.as_str());
            }
        }

        let jaccard_dist = if f_anchor.is_empty() && f_recent.is_empty() {
            0.0
        } else {
            let inter = f_anchor.intersection(&f_recent).count() as f64;
            let union = f_anchor.union(&f_recent).count() as f64;
            1.0 - (inter / (union + self.config.epsilon))
        };

        let omega = self.config.omega_s.clamp(0.0, 1.0);
        (omega * jsd + (1.0 - omega) * jaccard_dist).clamp(0.0, 1.0)
    }

    /// Noise-to-signal degradation Phi_noise(t) in [0, 1].
    pub fn phi_noise(&self, t_stale: usize, t_used: usize) -> f64 {
        (t_stale as f64 / (t_used as f64 + self.config.epsilon)).clamp(0.0, 1.0)
    }

    /// Evaluates the full turn history and returns the HealthBreakdown for each turn,
    /// or `None` if `history` is empty.
    pub fn evaluate_series(&self, history: &[TurnTelemetry]) -> Vec<HealthBreakdown> {
        let mut out = Vec::with_capacity(history.len());
        let mut prev_diag_hashes: Vec<u64> = Vec::new();
        let mut seen_edits: FxHashMap<(String, usize, usize), usize> = FxHashMap::default();
        let mut ewma_e = 0.0f64;
        let mut consecutive_short = 0usize;

        for (idx, turn) in history.iter().enumerate() {
            let p_tok = self.p_tok(turn.t_used);
            let p_mid = self.p_mid(&turn.active_blocks);
            let d_drift = self.d_drift(&history[..=idx]);
            let phi_noise = self.phi_noise(turn.t_stale, turn.t_used);

            // Error recurrence via SimHash64 (Hamming <= threshold)
            let mut recurring_diags = 0usize;
            let mut cur_hashes = Vec::with_capacity(turn.diagnostics.len());
            for diag in &turn.diagnostics {
                let h = simhash64(diag);
                if h != 0
                    && prev_diag_hashes
                        .iter()
                        .any(|&ph| hamming_distance(h, ph) <= self.config.simhash_hamming_threshold)
                {
                    recurring_diags += 1;
                }
                if h != 0 {
                    cur_hashes.push(h);
                }
            }
            let diag_ratio = if turn.diagnostics.is_empty() {
                0.0
            } else {
                recurring_diags as f64 / turn.diagnostics.len() as f64
            };
            prev_diag_hashes.extend(cur_hashes);

            // Repeated churn over same file/line ranges
            let mut repeated_churn = 0usize;
            let total_churn = turn.edited_ranges.len();
            for range in &turn.edited_ranges {
                let count = seen_edits.entry(range.clone()).or_insert(0);
                if *count > 0 {
                    repeated_churn += 1;
                }
                *count += 1;
            }
            let churn_ratio = repeated_churn as f64 / (total_churn as f64 + self.config.epsilon);

            if turn.is_short_corrective {
                consecutive_short += 1;
            } else {
                consecutive_short = 0;
            }
            let corrective_density = (consecutive_short as f64 / 3.0).min(1.0);

            let e_t = (0.50 * diag_ratio + 0.30 * churn_ratio.min(1.0) + 0.20 * corrective_density)
                .clamp(0.0, 1.0);
            ewma_e = self.config.ewma_alpha * e_t + (1.0 - self.config.ewma_alpha) * ewma_e;
            let r_poison = (self.config.eta_poison * ewma_e
                + (1.0 - self.config.eta_poison) * churn_ratio.min(1.0))
            .clamp(0.0, 1.0);

            let w = self.normalized_weights();
            let contribs = [
                (DominantFactor::TokenSaturation, w[0] * p_tok),
                (DominantFactor::AttentionDilution, w[1] * p_mid),
                (DominantFactor::SemanticDrift, w[2] * d_drift),
                (DominantFactor::ErrorPoisoning, w[3] * r_poison),
                (DominantFactor::NoiseRatio, w[4] * phi_noise),
            ];
            let risk_h: f64 = contribs
                .iter()
                .map(|(_, v)| *v)
                .sum::<f64>()
                .clamp(0.0, 1.0);
            let health_score = (1.0 - risk_h).clamp(0.0, 1.0);
            let dominant_factor = contribs
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(f, _)| *f)
                .unwrap_or(DominantFactor::TokenSaturation);

            out.push(HealthBreakdown {
                turn: turn.turn,
                p_tok,
                p_mid,
                d_drift,
                r_poison,
                phi_noise,
                risk_h,
                health_score,
                dominant_factor,
            });
        }
        out
    }

    /// Evaluates the latest turn in `history`.
    pub fn evaluate(&self, history: &[TurnTelemetry]) -> Option<HealthBreakdown> {
        self.evaluate_series(history).pop()
    }

    fn normalized_weights(&self) -> [f64; 5] {
        let sum: f64 = self.config.weights.iter().sum();
        if sum <= 0.0 {
            return [0.2; 5];
        }
        let mut w = self.config.weights;
        for v in &mut w {
            *v /= sum;
        }
        w
    }

    fn sparse_jsd(&self, anchor: &[TurnTelemetry], recent: &[TurnTelemetry]) -> f64 {
        let mut df: FxHashMap<&str, usize> = FxHashMap::default();
        let total_docs = (anchor.len() + recent.len()) as f64;

        for t in anchor.iter().chain(recent.iter()) {
            let mut seen: FxHashSet<&str> = FxHashSet::default();
            for term in t
                .ast_symbols
                .iter()
                .chain(t.active_files.iter())
                .chain(t.lexical_terms.iter())
            {
                seen.insert(term.as_str());
            }
            for term in seen {
                *df.entry(term).or_insert(0) += 1;
            }
        }

        let p = self.weighted_dist(anchor, &df, total_docs);
        let q = self.weighted_dist(recent, &df, total_docs);
        jensen_shannon_divergence(&p, &q)
    }

    fn weighted_dist<'a>(
        &self,
        turns: &[TurnTelemetry],
        df: &FxHashMap<&'a str, usize>,
        total_docs: f64,
    ) -> FxHashMap<&'a str, f64> {
        let mut weights: FxHashMap<&'a str, f64> = FxHashMap::default();
        // Map back from &str in `df` keys to avoid lifetime issues by looking up key-value
        for t in turns {
            for (term, boost) in t
                .ast_symbols
                .iter()
                .map(|s| (s.as_str(), 1.5))
                .chain(t.active_files.iter().map(|s| (s.as_str(), 1.25)))
                .chain(t.lexical_terms.iter().map(|s| (s.as_str(), 1.0)))
            {
                if let Some((&k, &doc_freq)) = df.get_key_value(term) {
                    let idf = (1.0 + total_docs / (1.0 + doc_freq as f64)).ln();
                    *weights.entry(k).or_insert(0.0) += boost * idf;
                }
            }
        }
        let sum: f64 = weights.values().sum();
        if sum > 0.0 {
            for v in weights.values_mut() {
                *v /= sum;
            }
        }
        weights
    }
}

/// Computes normalized Jensen-Shannon Divergence using log_2, guaranteed in [0, 1].
pub fn jensen_shannon_divergence(p: &FxHashMap<&str, f64>, q: &FxHashMap<&str, f64>) -> f64 {
    if p.is_empty() && q.is_empty() {
        return 0.0;
    }
    let mut keys: FxHashSet<&str> = FxHashSet::default();
    keys.extend(p.keys().copied());
    keys.extend(q.keys().copied());

    let mut jsd = 0.0;
    for k in keys {
        let pv = p.get(k).copied().unwrap_or(0.0);
        let qv = q.get(k).copied().unwrap_or(0.0);
        let mv = 0.5 * (pv + qv);
        if mv <= 0.0 {
            continue;
        }
        if pv > 0.0 {
            jsd += 0.5 * pv * (pv / mv).log2();
        }
        if qv > 0.0 {
            jsd += 0.5 * qv * (qv / mv).log2();
        }
    }
    jsd.clamp(0.0, 1.0)
}
