use pctx_core::core::ast::AstSkeletonizer;
use pctx_core::core::handoff::{HandoffCompiler, HandoffInput};
use pctx_core::core::ports::{ApproxTokenizer, FileDiff};

#[test]
fn handoff_compiler_builds_deterministic_snapshot_within_budget() {
    let input = HandoffInput {
        session_id: "sess-42".into(),
        turn: 8,
        user_turns: vec![
            "Never use unwrap() in library code.".into(),
            "Always preserve backward-compatible JSON fields.".into(),
        ],
        net_diffs: vec![FileDiff {
            path: "src/core/math/scorer.rs".into(),
            hunks: vec!["@@ -10,2 +10,3 @@\n+pub fn p_tok(&self) -> f64".into()],
            added_lines: 1,
            removed_lines: 0,
        }],
        workspace_files: vec![
            (
                "src/core/math/scorer.rs".into(),
                "rust".into(),
                "pub struct ContextScorer {}\nimpl ContextScorer {\n    pub fn evaluate(&self) {}\n}\n".into(),
            ),
            (
                "src/core/math/solver.rs".into(),
                "rust".into(),
                "// uses ContextScorer\npub fn solve_horizon() {}\n".into(),
            ),
        ],
        active_files: vec!["src/core/math/scorer.rs".into()],
        active_symbols: vec!["ContextScorer".into()],
        last_build_passed: Some(true),
        last_build_log: Some("Finished dev".into()),
        next_step: "Run criterion benchmarks".into(),
        target_max_tokens: 1500,
    };

    let compiler = HandoffCompiler;
    let ast = AstSkeletonizer::new();
    let tok = ApproxTokenizer;

    let art1 = compiler.compile(&input, &ast, &tok);
    let art2 = compiler.compile(&input, &ast, &tok);

    assert_eq!(art1.markdown, art2.markdown);
    assert!(art1.snapshot.estimated_tokens <= 1500);
    assert!(art1.snapshot.rho_fidelity >= 0.99);
    assert_eq!(art1.snapshot.invariants.len(), 2);
    assert!(art1
        .snapshot
        .ast_neighborhood
        .contains_key("src/core/math/solver.rs"));
    assert!(art1.markdown.contains("[BUILD_OK @ turn 8]"));
}
