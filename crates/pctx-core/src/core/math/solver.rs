use serde::{Deserialize, Serialize};

use super::config::ScorerConfig;
use super::scorer::{HealthBreakdown, TurnTelemetry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetReason {
    CriticalHealth,
    ErrorThrashing,
    OptimalHorizonReached,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ResetRecommendation {
    Continue {
        remaining_optimal_turns: usize,
        projected_n_star: usize,
    },
    PrepareHandoff {
        remaining_optimal_turns: usize,
        projected_n_star: usize,
    },
    ResetNow {
        reason: ResetReason,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolverOutput {
    pub current_turn: usize,
    pub n_star: usize,
    pub min_avg_cost: f64,
    pub handoff_cost: f64,
    pub recommendation: ResetRecommendation,
}

#[derive(Debug, Clone)]
pub struct OptimalHorizonSolver {
    config: ScorerConfig,
}

impl OptimalHorizonSolver {
    pub fn new(config: ScorerConfig) -> Self {
        Self { config }
    }

    pub fn solve(
        &self,
        history: &[TurnTelemetry],
        breakdowns: &[HealthBreakdown],
    ) -> Option<SolverOutput> {
        let n_obs = history.len().min(breakdowns.len());
        if n_obs == 0 {
            return None;
        }
        let latest_turn = &history[n_obs - 1];
        let latest_health = &breakdowns[n_obs - 1];
        let t = n_obs;

        let t_series: Vec<f64> = history[..n_obs].iter().map(|h| h.t_used as f64).collect();
        let h_series: Vec<f64> = breakdowns[..n_obs].iter().map(|b| b.risk_h).collect();

        let (t_level, t_trend) = holt_fit(&t_series, self.config.holt_alpha, self.config.holt_beta);
        let (h_level, h_trend) = holt_fit(&h_series, self.config.holt_alpha, self.config.holt_beta);

        let fidelity = latest_turn.handoff_fidelity.clamp(0.0, 1.0);
        let c_handoff = self.config.c_setup + self.config.c_loss * (1.0 - fidelity);

        // Precompute cumulative observed turn costs C_turn(1..t)
        let mut cum_cost = Vec::with_capacity(t + self.config.k_max + 1);
        cum_cost.push(0.0);
        for k in 0..t {
            let c = self.c_turn(t_series[k], h_series[k]);
            cum_cost.push(cum_cost[k] + c);
        }

        // Project C_turn(t+1 .. t+k_max) via Holt forecasts
        for step in 1..=self.config.k_max {
            let t_hat = (t_level + step as f64 * t_trend).max(0.0);
            let h_hat = (h_level + step as f64 * h_trend).clamp(0.0, 1.0);
            let c = self.c_turn(t_hat, h_hat);
            let prev = *cum_cost.last().unwrap_or(&0.0);
            cum_cost.push(prev + c);
        }

        let mut best_n = t;
        let mut min_j = f64::INFINITY;
        for (cand_n, &cost) in cum_cost
            .iter()
            .enumerate()
            .skip(t)
            .take(self.config.k_max + 1)
        {
            let j_n = (c_handoff + cost) / cand_n as f64;
            if j_n < min_j {
                min_j = j_n;
                best_n = cand_n;
            }
        }

        let remaining = best_n.saturating_sub(t);
        let recommendation = if latest_health.risk_h >= self.config.theta_crit {
            ResetRecommendation::ResetNow {
                reason: ResetReason::CriticalHealth,
            }
        } else if latest_health.r_poison >= self.config.theta_poison {
            ResetRecommendation::ResetNow {
                reason: ResetReason::ErrorThrashing,
            }
        } else if best_n == t {
            ResetRecommendation::ResetNow {
                reason: ResetReason::OptimalHorizonReached,
            }
        } else if remaining <= self.config.prepare_handoff_margin {
            ResetRecommendation::PrepareHandoff {
                remaining_optimal_turns: remaining,
                projected_n_star: best_n,
            }
        } else {
            ResetRecommendation::Continue {
                remaining_optimal_turns: remaining,
                projected_n_star: best_n,
            }
        };

        Some(SolverOutput {
            current_turn: t,
            n_star: best_n,
            min_avg_cost: min_j,
            handoff_cost: c_handoff,
            recommendation,
        })
    }

    #[inline]
    fn c_turn(&self, t_used: f64, risk_h: f64) -> f64 {
        let tok_term = self.config.c_tok * (t_used / self.config.t_eff.max(1.0));
        let z = self.config.gamma * (risk_h - self.config.h0);
        let sigma = 1.0 / (1.0 + (-z).exp());
        tok_term + self.config.c_fail * sigma
    }
}

/// Holt's Double Exponential Smoothing returning `(level, trend)`.
fn holt_fit(series: &[f64], alpha: f64, beta: f64) -> (f64, f64) {
    if series.is_empty() {
        return (0.0, 0.0);
    }
    if series.len() == 1 {
        return (series[0], 0.0);
    }
    let a = alpha.clamp(0.01, 0.99);
    let b = beta.clamp(0.01, 0.99);

    let mut level = series[0];
    let mut trend = series[1] - series[0];

    for &y in &series[1..] {
        let prev_level = level;
        level = a * y + (1.0 - a) * (prev_level + trend);
        trend = b * (level - prev_level) + (1.0 - b) * trend;
    }
    (level, trend)
}
