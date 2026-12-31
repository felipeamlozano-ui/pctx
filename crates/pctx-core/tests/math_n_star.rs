use rustc_hash::FxHashMap;

use pctx_core::core::math::scorer::jensen_shannon_divergence;
use pctx_core::core::math::{
    ContextBlock, ContextScorer, OptimalHorizonSolver, ResetReason, ResetRecommendation,
    ScorerConfig, TurnTelemetry,
};

#[allow(clippy::too_many_arguments)]
fn make_turn(
    turn: usize,
    t_used: usize,
    files: &[&str],
    symbols: &[&str],
    terms: &[&str],
    diagnostics: &[&str],
    edited_ranges: &[(&str, usize, usize)],
    is_short_corrective: bool,
) -> TurnTelemetry {
    TurnTelemetry {
        turn,
        t_used,
        t_stale: 0,
        active_blocks: vec![ContextBlock {
            id: "active".into(),
            norm_pos: 0.1,
            tokens: 1000,
            active: true,
        }],
        active_files: files.iter().map(|s| (*s).to_string()).collect(),
        ast_symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
        lexical_terms: terms.iter().map(|s| (*s).to_string()).collect(),
        diagnostics: diagnostics.iter().map(|s| (*s).to_string()).collect(),
        edited_ranges: edited_ranges
            .iter()
            .map(|(f, s, e)| ((*f).to_string(), *s, *e))
            .collect(),
        is_short_corrective,
        handoff_fidelity: 0.92,
    }
}

#[test]
fn p_tok_is_strictly_monotonic_and_bounded() {
    let scorer = ContextScorer::new(ScorerConfig::default());
    let mut prev = scorer.p_tok(0);
    assert_eq!(prev, 0.0);
    for t in (1_000..=200_000).step_by(5_000) {
        let cur = scorer.p_tok(t);
        assert!(cur > prev, "p_tok must strictly increase at {t}");
        assert!((0.0..1.0).contains(&cur), "p_tok must be in [0, 1)");
        prev = cur;
    }
}

#[test]
fn jsd_is_symmetric_and_bounded() {
    let mut p = FxHashMap::default();
    p.insert("alpha", 0.7);
    p.insert("beta", 0.3);

    let mut q = FxHashMap::default();
    q.insert("beta", 0.4);
    q.insert("gamma", 0.6);

    let d_pq = jensen_shannon_divergence(&p, &q);
    let d_qp = jensen_shannon_divergence(&q, &p);
    assert!((d_pq - d_qp).abs() < 1e-12, "JSD must be symmetric");
    assert!((0.0..=1.0).contains(&d_pq), "JSD must be in [0, 1]");
    assert!(jensen_shannon_divergence(&p, &p) < 1e-12);
}

#[test]
fn drift_is_zero_within_anchor_window() {
    let cfg = ScorerConfig {
        k0_anchor_turns: 3,
        ..Default::default()
    };
    let scorer = ContextScorer::new(cfg);
    let history = vec![
        make_turn(
            1,
            2000,
            &["src/a.rs"],
            &["fn_a"],
            &["parse"],
            &[],
            &[],
            false,
        ),
        make_turn(2, 4000, &["src/b.rs"], &["fn_b"], &["lex"], &[], &[], false),
        make_turn(
            3,
            6000,
            &["src/c.rs"],
            &["fn_c"],
            &["emit"],
            &[],
            &[],
            false,
        ),
    ];
    assert_eq!(scorer.d_drift(&history), 0.0);
}

#[test]
fn solver_projects_high_n_star_for_lean_stable_session() {
    let cfg = ScorerConfig::default();
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);

    let history: Vec<_> = (1..=5)
        .map(|t| {
            make_turn(
                t,
                2_000 + t * 800,
                &["src/core/math.rs"],
                &["ContextScorer", "solve"],
                &["horizon", "renewal"],
                &[],
                &[("src/core/math.rs", t * 10, t * 10 + 5)],
                false,
            )
        })
        .collect();

    let breakdowns = scorer.evaluate_series(&history);
    let out = solver.solve(&history, &breakdowns).expect("solver output");
    match out.recommendation {
        ResetRecommendation::Continue {
            remaining_optimal_turns,
            projected_n_star,
        } => {
            assert!(remaining_optimal_turns >= 5);
            assert!(projected_n_star >= 10);
        }
        other => panic!("expected Continue for lean session, got {other:?}"),
    }
}

#[test]
fn solver_drops_n_star_on_sudden_topic_shift() {
    let cfg = ScorerConfig {
        t_eff: 40_000.0,
        ..Default::default()
    };
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);

    let mut stable = Vec::new();
    for t in 1..=6 {
        stable.push(make_turn(
            t,
            10_000 + t * 2_000,
            &["src/auth.rs"],
            &["verify_jwt"],
            &["token", "jwt"],
            &[],
            &[("src/auth.rs", t * 5, t * 5 + 3)],
            false,
        ));
    }
    let stable_out = solver
        .solve(&stable, &scorer.evaluate_series(&stable))
        .expect("stable");

    // Sudden topic shift in turns 4..6 to completely disjoint files/symbols/terms
    let mut shifted = stable[..3].to_vec();
    for t in 4..=6 {
        shifted.push(make_turn(
            t,
            10_000 + t * 2_000,
            &["web/dashboard.tsx", "styles/theme.css"],
            &["ChartPanel", "useMetrics"],
            &["svg", "tooltip", "palette"],
            &[],
            &[("web/dashboard.tsx", t * 10, t * 10 + 5)],
            false,
        ));
    }
    let shifted_out = solver
        .solve(&shifted, &scorer.evaluate_series(&shifted))
        .expect("shifted");

    assert!(
        shifted_out.n_star < stable_out.n_star,
        "expected topic shift n_star ({}) < stable n_star ({})",
        shifted_out.n_star,
        stable_out.n_star
    );
}

#[test]
fn solver_triggers_reset_now_on_error_thrashing() {
    let cfg = ScorerConfig {
        theta_poison: 0.65,
        ..Default::default()
    };
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);

    let mut history = Vec::new();
    for t in 1..=7 {
        let diag = format!(
            "error[E0308]: mismatched types at src/core/solver.rs:{}:12 expected f64 found usize",
            40 + t
        );
        history.push(make_turn(
            t,
            15_000 + t * 1_000,
            &["src/core/solver.rs"],
            &["OptimalHorizonSolver"],
            &["mismatched", "types"],
            &[&diag],
            &[("src/core/solver.rs", 40, 55)],
            t > 2,
        ));
    }

    let breakdowns = scorer.evaluate_series(&history);
    let out = solver.solve(&history, &breakdowns).expect("solver");
    assert_eq!(
        out.recommendation,
        ResetRecommendation::ResetNow {
            reason: ResetReason::ErrorThrashing
        }
    );
}
