use proptest::prelude::*;

use pctx_core::core::ast::{AstCache, AstSkeletonizer};
use pctx_core::core::packer::{
    ContextCandidate, ContextPacker, KvPrefixPacker, LogEntropyFolder, PackerConfig, Tier,
};
use pctx_core::core::ports::{ApproxTokenizer, AstParser, CacheStore, Tokenizer};

#[test]
fn skeletonizer_reduces_rust_and_caches_by_blake3() {
    let body =
        "    let mut acc = 0;\n    for i in 0..100 {\n        acc += i * 2;\n    }\n    acc\n";
    let src = format!(
        "use std::collections::BTreeMap;\n\n\
         /// Important service struct\n\
         pub struct Engine {{\n    pub count: usize,\n}}\n\n\
         pub fn compute_alpha(x: usize) -> usize {{\n{body}}}\n\n\
         pub fn compute_beta(y: usize) -> usize {{\n{body}}}\n\n\
         pub fn compute_gamma(z: usize) -> usize {{\n{body}}}\n",
        body = body.repeat(4)
    );

    let skel = AstSkeletonizer::new();
    let cache = AstCache::new();
    let out1 = skel
        .skeletonize_cached("rust", &src, &cache)
        .expect("skeletonize");
    assert_eq!(cache.len(), 1);
    assert!(out1.skeleton.contains("pub struct Engine"));
    assert!(out1.skeleton.contains("pub fn compute_alpha"));
    assert!(out1.skeleton.contains("/* ..."));
    assert!(
        out1.skeleton.len() * 100 <= src.len() * 45,
        "expected >=55% reduction, got {} / {}",
        out1.skeleton.len(),
        src.len()
    );

    let out2 = skel
        .skeletonize_cached("rust", &src, &cache)
        .expect("cache hit");
    assert_eq!(out1.skeleton, out2.skeleton);
    assert_eq!(cache.len(), 1);
}

#[test]
fn skeletonizer_supports_python_ts_c_dart() {
    let skel = AstSkeletonizer::new();

    let py =
        "import os\n\ndef process(x):\n    a = x + 1\n    b = a * 2\n    c = b + 3\n    return c\n";
    let py_out = skel.skeletonize("python", py).expect("py");
    assert!(py_out.skeleton.contains("def process(x):"));
    assert!(py_out.skeleton.contains("# ..."));

    let ts = "export interface Config { port: number; }\nexport function start(c: Config): void {\n  const x = c.port;\n  console.log(x);\n  return;\n}\n";
    let ts_out = skel.skeletonize("typescript", ts).expect("ts");
    assert!(ts_out.skeleton.contains("export interface Config"));
    assert!(ts_out.skeleton.contains("export function start"));

    let c_src = "int add(int a, int b) {\n  int r = a + b;\n  int s = r * 2;\n  return s;\n}\n";
    let c_out = skel.skeletonize("c", c_src).expect("c");
    assert!(c_out.skeleton.contains("int add(int a, int b)"));

    let dart = "class App {\n  int run(int x) {\n    final a = x + 1;\n    final b = a * 2;\n    return b;\n  }\n}\n";
    let dart_out = skel.skeletonize("dart", dart).expect("dart");
    assert!(dart_out.skeleton.contains("class App"));
}

#[test]
fn log_entropy_folding_works() {
    assert_eq!(
        LogEntropyFolder::fold_build_log(4, "Compiling...\nFinished", true),
        "[BUILD_OK @ turn 4]"
    );
    let err = "error: fail\n  at frame1\n  at frame1\n  at frame1\nend";
    let folded = LogEntropyFolder::fold_build_log(5, err, false);
    assert!(folded.contains("[... repeated 2 times]"));
}

proptest! {
    #[test]
    fn prop_packer_never_exceeds_budget(
        budget in 0usize..4000,
        items in prop::collection::vec(
            (1usize..800, 0.0f64..100.0, 0usize..10, any::<bool>()),
            0..40
        )
    ) {
        let tokenizer = ApproxTokenizer;
        let packer = ContextPacker::new(PackerConfig::default());
        let candidates: Vec<ContextCandidate> = items
            .into_iter()
            .enumerate()
            .map(|(i, (len, rel, age, is_active))| {
                let full = "x".repeat(len * 4);
                let skel = "s".repeat((len / 2).max(1) * 4);
                ContextCandidate {
                    id: format!("id_{i}"),
                    path: format!("src/mod_{i}.rs"),
                    tier: if is_active { Tier::Active } else { Tier::SemiStable },
                    relevance: rel,
                    age_turns: age,
                    is_active,
                    dependencies: Vec::new(),
                    full_content: full,
                    skeleton_content: Some(skel),
                    symbol_summary: format!("mod_{i}"),
                }
            })
            .collect();

        let selected = packer.pack(&candidates, budget, &tokenizer);
        let total_tokens: usize = selected.iter().map(|u| u.tokens).sum();
        let recomputed: usize = selected.iter().map(|u| tokenizer.count_tokens(&u.content)).sum();
        prop_assert_eq!(total_tokens, recomputed);
        prop_assert!(total_tokens <= budget);
    }

    #[test]
    fn prop_kv_prefix_hashes_invariant_to_insertion_order(
        entries in prop::collection::vec(
            (0u8..4, "[a-z]{3,8}", "[a-z0-9 ]{10,60}"),
            1..20
        )
    ) {
        let tokenizer = ApproxTokenizer;
        let packer = ContextPacker::new(PackerConfig::default());

        // Deduplicate by (tier, path) so BTreeMap keys are unique
        let mut seen = std::collections::BTreeSet::new();
        let mut candidates = Vec::new();
        for (tier_idx, name, body) in entries {
            let tier = match tier_idx {
                0 => Tier::Immutable,
                1 => Tier::SemiStable,
                2 => Tier::Active,
                _ => Tier::Volatile,
            };
            let path = format!("src/{name}.rs");
            if seen.insert((tier as u8, path.clone())) {
                candidates.push(ContextCandidate {
                    id: path.clone(),
                    path,
                    tier,
                    relevance: 10.0,
                    age_turns: 0,
                    is_active: tier == Tier::Active,
                    dependencies: Vec::new(),
                    full_content: body,
                    skeleton_content: None,
                    symbol_summary: String::new(),
                });
            }
        }

        let sel_fwd = packer.pack(&candidates, 100_000, &tokenizer);
        let mut rev_candidates = candidates;
        rev_candidates.reverse();
        let sel_rev = packer.pack(&rev_candidates, 100_000, &tokenizer);

        let pack_fwd = KvPrefixPacker::pack_canonical(&sel_fwd, &[]);
        let pack_rev = KvPrefixPacker::pack_canonical(&sel_rev, &[]);

        prop_assert_eq!(pack_fwd.blocks.len(), pack_rev.blocks.len());
        for (a, b) in pack_fwd.blocks.iter().zip(pack_rev.blocks.iter()) {
            prop_assert_eq!(a.prefix_hash, b.prefix_hash);
            prop_assert_eq!(a.block_hash, b.block_hash);
        }
        prop_assert_eq!(pack_fwd.serialized, pack_rev.serialized);
    }
}
