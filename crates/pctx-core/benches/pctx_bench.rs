use criterion::{black_box, criterion_group, criterion_main, Criterion};

use pctx_core::core::ast::{AstCache, AstSkeletonizer};
use pctx_core::core::math::{
    ContextBlock, ContextScorer, OptimalHorizonSolver, ScorerConfig, TurnTelemetry,
};
use pctx_core::core::ports::AstParser;

fn build_synthetic_session(turns: usize) -> Vec<TurnTelemetry> {
    (1..=turns)
        .map(|t| TurnTelemetry {
            turn: t,
            t_used: 1_500 + t * 900,
            t_stale: t * 80,
            active_blocks: vec![
                ContextBlock {
                    id: "sys".into(),
                    norm_pos: 0.05,
                    tokens: 800,
                    active: true,
                },
                ContextBlock {
                    id: "mid".into(),
                    norm_pos: 0.5,
                    tokens: 400,
                    active: true,
                },
            ],
            active_files: vec![format!("src/mod_{}.rs", t % 5)],
            ast_symbols: vec![format!("sym_{}", t % 7)],
            lexical_terms: vec!["context".into(), "horizon".into(), "ast".into()],
            diagnostics: if t % 9 == 0 {
                vec!["error[E0308]: mismatched types at src/lib.rs:42".into()]
            } else {
                Vec::new()
            },
            edited_ranges: vec![(format!("src/mod_{}.rs", t % 5), 10, 30)],
            is_short_corrective: false,
            handoff_fidelity: 0.92,
        })
        .collect()
}

fn bench_n_star_100_turns(c: &mut Criterion) {
    let history = build_synthetic_session(100);
    let cfg = ScorerConfig::default();
    let scorer = ContextScorer::new(cfg.clone());
    let solver = OptimalHorizonSolver::new(cfg);

    c.bench_function("n_star_eval_and_solve_100_turns", |b| {
        b.iter(|| {
            let breakdowns = scorer.evaluate_series(black_box(&history));
            let out = solver.solve(black_box(&history), black_box(&breakdowns));
            black_box(out)
        })
    });
}

fn bench_ast_skeletonizer_500_lines(c: &mut Criterion) {
    let fn_block = "pub fn compute_item(x: usize) -> usize {\n    let a = x + 1;\n    let b = a * 2;\n    let c = b + 3;\n    c\n}\n";
    let src = fn_block.repeat(84); // ~504 lines
    let skel = AstSkeletonizer::new();
    let cache = AstCache::new();
    let _ = skel.skeletonize_cached("rust", &src, &cache);

    c.bench_function("ast_skeletonizer_500_lines_cold", |b| {
        b.iter(|| black_box(skel.skeletonize("rust", black_box(&src))))
    });

    c.bench_function("ast_skeletonizer_500_lines_blake3_cache_hit", |b| {
        b.iter(|| black_box(skel.skeletonize_cached("rust", black_box(&src), &cache)))
    });
}

criterion_group!(
    benches,
    bench_n_star_100_turns,
    bench_ast_skeletonizer_500_lines
);
criterion_main!(benches);
