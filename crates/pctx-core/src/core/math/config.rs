use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScorerConfig {
    /// Effective usable context window in tokens (not nominal provider max).
    pub t_eff: f64,
    /// Superlinear saturation exponent (default 2.5).
    pub p_exp: f64,
    /// Saturation scale factor (default 1.8).
    pub lambda: f64,
    /// Numerical stability epsilon (default 1e-9).
    pub epsilon: f64,
    /// Lost-in-the-middle U-profile depth kappa in [0, 0.7] (default 0.5).
    pub kappa: f64,
    /// Anchor window size k0 in turns (default 3).
    pub k0_anchor_turns: usize,
    /// Recent sliding window size w in turns (default 4).
    pub w_recent_turns: usize,
    /// Weight of JSD vs Jaccard in semantic/structural drift (default 0.65).
    pub omega_s: f64,
    /// EWMA smoothing factor alpha in (0, 1) for error poisoning (default 0.35).
    pub ewma_alpha: f64,
    /// Mixing weight eta between EWMA error signal and repeated churn (default 0.6).
    pub eta_poison: f64,
    /// SimHash Hamming distance threshold for recurring errors (default 3).
    pub simhash_hamming_threshold: u32,
    /// Composite risk weights [P_tok, P_mid, D_drift, R_poison, Phi_noise], summing to 1.0.
    pub weights: [f64; 5],
    /// Token cost coefficient in C_turn.
    pub c_tok: f64,
    /// Failure risk coefficient in C_turn.
    pub c_fail: f64,
    /// Logistic steepness gamma in C_turn.
    pub gamma: f64,
    /// Risk inflection point h0 in C_turn.
    pub h0: f64,
    /// Fixed handoff setup friction c_setup.
    pub c_setup: f64,
    /// Information loss friction c_loss.
    pub c_loss: f64,
    /// Lookahead horizon K_max for OptimalHorizonSolver.
    pub k_max: usize,
    /// Holt double exponential smoothing level factor.
    pub holt_alpha: f64,
    /// Holt double exponential smoothing trend factor.
    pub holt_beta: f64,
    /// Critical composite risk threshold triggering ResetNow.
    pub theta_crit: f64,
    /// Poisoning/thrashing threshold triggering ResetNow.
    pub theta_poison: f64,
    /// Remaining turns margin triggering PrepareHandoff.
    pub prepare_handoff_margin: usize,
}

impl Default for ScorerConfig {
    fn default() -> Self {
        Self {
            t_eff: 128_000.0,
            p_exp: 2.5,
            lambda: 1.8,
            epsilon: 1e-9,
            kappa: 0.5,
            k0_anchor_turns: 3,
            w_recent_turns: 4,
            omega_s: 0.65,
            ewma_alpha: 0.35,
            eta_poison: 0.6,
            simhash_hamming_threshold: 3,
            weights: [0.28, 0.17, 0.20, 0.22, 0.13],
            c_tok: 1.0,
            c_fail: 4.5,
            gamma: 8.0,
            h0: 0.55,
            c_setup: 1.2,
            c_loss: 2.5,
            k_max: 30,
            holt_alpha: 0.4,
            holt_beta: 0.2,
            theta_crit: 0.85,
            theta_poison: 0.78,
            prepare_handoff_margin: 2,
        }
    }
}
