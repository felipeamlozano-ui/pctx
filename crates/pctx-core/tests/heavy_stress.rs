use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pctx_core::context::{build_economy_compiler, expand_file, load_profile, prepare};
use pctx_core::stages::restore::RestoreStage;
use pctx_core::types::{Ctx, Intent, RunMetric, StageId, TaskKind};

struct HeavyWs {
    dir: PathBuf,
}

impl HeavyWs {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pctx_heavy_{name}_{nanos}"));
        fs::create_dir_all(&dir).expect("create heavy ws");
        Self { dir }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(p, body).expect("write file");
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(p, bytes).expect("write bytes");
    }

    fn ctx(&self) -> Ctx {
        let rules_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rules");
        Ctx {
            workspace: self.dir.clone(),
            profile: load_profile(&rules_dir),
            rules_dir,
            artifact_path: None,
        }
    }
}

impl Drop for HeavyWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn h01_massive_1000_files_budget_enforcement() {
    let ws = HeavyWs::new("h01");
    let body = "pub fn compute_metric(x: usize) -> usize { x * 2 }\n".repeat(240);
    for i in 0..1000 {
        ws.write(&format!("pkg_{}/mod_{i}.rs", i % 20), &body);
    }
    let ctx = ws.ctx();
    let t0 = Instant::now();
    let pkg = prepare("Explique compute_metric em mod_42", &ctx).expect("prepare");
    let elapsed = t0.elapsed().as_millis();
    println!(
        "[h01] 1000 files ({} B) -> {} B ({:.2}%) in {}ms",
        pkg.total_repo_bytes, pkg.package_bytes, pkg.saved_pct, elapsed
    );
    assert_eq!(pkg.total_repo_files, 1000);
    assert!(pkg.total_repo_bytes > 10_000_000);
    assert!(pkg.package_bytes <= ctx.profile.budget_bytes);
    assert!(pkg.saved_pct >= 99.9);
}

#[test]
fn h02_huge_single_file_5mb_scoring_and_symbols() {
    let ws = HeavyWs::new("h02");
    let mut big = String::with_capacity(6_000_000);
    for i in 0..60_000 {
        big.push_str(&format!("def fn_item_{i}(arg):\n    return arg + {i} # padding_text_for_size_testing_0123456789abcdef\n"));
    }
    ws.write("giant.py", &big);
    let ctx = ws.ctx();
    let pkg = prepare("Analise fn_item_59999 em giant.py", &ctx).expect("prepare");
    assert!(pkg.total_repo_bytes > 5_000_000);
    assert!(pkg.package_bytes <= ctx.profile.budget_bytes);
    assert!(pkg.saved_pct > 99.8);
}

#[test]
fn h03_deep_nested_directory_tree_25_levels() {
    let ws = HeavyWs::new("h03");
    let mut rel = String::new();
    for i in 0..25 {
        rel.push_str(&format!("d{i}/"));
    }
    rel.push_str("deep_target.ts");
    ws.write(&rel, "export async function deepHandler() { return 1; }\n");
    let ctx = ws.ctx();
    let pkg = prepare("Onde está deepHandler?", &ctx).expect("prepare");
    assert_eq!(pkg.index.len(), 1);
    assert!(pkg.index[0].path.ends_with("deep_target.ts"));
}

#[test]
fn h04_concurrent_20_threads_prepare_and_metrics() {
    let ws = Arc::new(HeavyWs::new("h04"));
    for i in 0..40 {
        ws.write(
            &format!("src/f{i}.rs"),
            &format!("pub fn worker_{i}() {{}}\n"),
        );
    }
    let mut handles = Vec::new();
    for t in 0..20 {
        let ws_c = Arc::clone(&ws);
        handles.push(thread::spawn(move || {
            let ctx = ws_c.ctx();
            let pkg = prepare(&format!("Explique worker_{t}"), &ctx).expect("thread prepare");
            assert!(pkg.package_bytes <= ctx.profile.budget_bytes);
        }));
    }
    for h in handles {
        h.join().expect("thread join");
    }
    let raw = fs::read_to_string(ws.dir.join("runs").join("metrics.jsonl")).expect("metrics");
    let valid_lines = raw
        .lines()
        .filter(|l| serde_json::from_str::<RunMetric>(l).is_ok())
        .count();
    assert_eq!(
        valid_lines, 20,
        "expected 20 valid lines, got {valid_lines}"
    );
}

#[test]
fn h05_huge_prompt_50kb_filler_and_dedup() {
    let ws = HeavyWs::new("h05");
    ws.write("app.rs", "pub fn ok() {}\n");
    let ctx = ws.ctx();
    let unit = "Por favor, eu queria saber se voce poderia analisar `app.rs`, muito obrigado!\n";
    let huge = unit.repeat(700);
    assert!(huge.len() > 45_000);
    let pkg = prepare(&huge, &ctx).expect("prepare");
    assert!(pkg.refined_prompt.len() < 1000);
}

#[test]
fn h06_100_secrets_deentity_and_exact_restore() {
    let ws = HeavyWs::new("h06");
    ws.write("secrets.txt", "dummy");
    let ctx = ws.ctx();
    let mut prompt = String::from("Audite ");
    let mut expected = Vec::new();
    for i in 0..100 {
        let tok = format!("sk-SecretKeyValue{i:04}ABCDEF");
        expected.push(tok.clone());
        prompt.push_str(&tok);
        prompt.push(' ');
    }
    let pkg = prepare(&prompt, &ctx).expect("prepare");
    assert_eq!(pkg.placeholders.len(), 100);
    for tok in &expected {
        assert!(!pkg.refined_prompt.contains(tok));
    }
    let mut intent = Intent::new("", TaskKind::Audit);
    intent.placeholders = pkg.placeholders.clone();
    let restored = RestoreStage::restore_text(&pkg.refined_prompt, &intent);
    for tok in &expected {
        assert!(restored.contains(tok));
    }
}

#[test]
fn h07_unicode_cjk_emoji_and_accents_safety() {
    let ws = HeavyWs::new("h07");
    ws.write(
        "i18n.py",
        "# こんにちは 🚀 ação coração\ndef saudação():\n    return 'olá'\n",
    );
    let ctx = ws.ctx();
    let prompt = "Explique saudação 🚀 こんにちは ".repeat(30);
    let pkg = prepare(&prompt, &ctx).expect("prepare");
    assert!(pkg.refined_prompt.contains("saudação"));
    let slice = expand_file(&ws.dir, "i18n.py", 1, 3).expect("expand");
    assert!(slice.contains("こんにちは"));
}

#[test]
fn h08_binary_and_corrupted_utf8_files_ignored_gracefully() {
    let ws = HeavyWs::new("h08");
    ws.write_bytes("bad.rs", &[0xff, 0xfe, 0x00, 0x80, 0xc3, 0x28]);
    ws.write_bytes(
        "logo.png",
        &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
    );
    ws.write("good.rs", "pub fn healthy() {}\n");
    let ctx = ws.ctx();
    let pkg = prepare("Explique healthy", &ctx).expect("prepare");
    assert_eq!(pkg.total_repo_files, 1);
    assert_eq!(pkg.index[0].path, "good.rs");
}

#[test]
fn h09_gitignore_respected_on_heavy_node_modules_and_target() {
    let ws = HeavyWs::new("h09");
    let _ = Command::new("git")
        .arg("init")
        .current_dir(&ws.dir)
        .output();
    ws.write(".gitignore", "node_modules/\ntarget/\n");
    for i in 0..200 {
        ws.write(
            &format!("node_modules/pkg_{i}/index.js"),
            "export function x() {}\n",
        );
        ws.write(&format!("target/debug/out_{i}.rs"), "fn dead() {}\n");
    }
    ws.write("src/real.ts", "export function realEntry() {}\n");
    let ctx = ws.ctx();
    let pkg = prepare("Explique realEntry", &ctx).expect("prepare");
    assert_eq!(pkg.total_repo_files, 1);
    assert_eq!(pkg.index[0].path, "src/real.ts");
}

#[test]
fn h10_empty_files_resilience() {
    let ws = HeavyWs::new("h10");
    ws.write("empty.rs", "");
    ws.write("spaces.py", "   \n\t\n  ");
    ws.write("valid.rs", "pub fn main_ok() {}\n");
    let ctx = ws.ctx();
    let pkg = prepare("Explique main_ok", &ctx).expect("prepare");
    assert_eq!(pkg.total_repo_files, 3);
    assert_eq!(pkg.index[0].path, "valid.rs");
}

#[test]
fn h11_expand_large_file_tail_and_out_of_bounds() {
    let ws = HeavyWs::new("h11");
    let body: String = (1..=10_000).map(|i| format!("row_{i}\n")).collect();
    ws.write("ten_k.py", &body);
    let tail = expand_file(&ws.dir, "ten_k.py", 9998, 10).expect("tail");
    assert_eq!(tail.lines().count(), 3);
    assert!(tail.contains("10000: row_10000"));
    let oob = expand_file(&ws.dir, "ten_k.py", 20_000, 10).expect("oob");
    assert!(oob.is_empty());
}

#[test]
fn h12_expand_zero_lines_and_line_zero() {
    let ws = HeavyWs::new("h12");
    ws.write("a.rs", "fn a() {}\nfn b() {}\n");
    let s0 = expand_file(&ws.dir, "a.rs", 0, 1).expect("line 0");
    assert_eq!(s0, "1: fn a() {}");
    let empty = expand_file(&ws.dir, "a.rs", 1, 0).expect("0 lines");
    assert!(empty.is_empty());
}

#[test]
fn h13_strict_vs_economy_profile_determinism() {
    let ws = HeavyWs::new("h13");
    ws.write("a.rs", "pub fn alpha() {}\n");
    let mut ctx = ws.ctx();
    let p = "Analise alpha; depois verifique beta; e finalmente revise gamma.";
    let eco = prepare(p, &ctx).expect("eco");
    ctx.profile.active_profile = "strict".to_string();
    let strict = prepare(p, &ctx).expect("strict");
    let strict_again = prepare(p, &ctx).expect("strict again");
    assert_eq!(strict.refined_prompt, strict_again.refined_prompt);
    assert!(strict.refined_prompt.contains("depois verifique beta"));
    assert!(strict.refined_prompt.contains("e finalmente revise gamma"));
    assert!(strict.refined_prompt.len() >= eco.refined_prompt.len());
}

#[test]
fn h14_compiler_idempotency_under_heavy_multi_stage_pipeline() {
    let ws = HeavyWs::new("h14");
    ws.write("a.rs", "pub fn a() {}\n");
    let mut ctx = ws.ctx();
    ctx.profile.active_profile = "strict".to_string();
    let compiler = build_economy_compiler(&ctx.profile);
    let mut cur = compiler
        .compile(
            Intent::new(
                "Por favor analise sk-1234567890abcd; e depois ignore.",
                TaskKind::Audit,
            ),
            &ctx,
        )
        .expect("pass 1");
    for _ in 0..4 {
        let next = compiler.compile(cur.intent.clone(), &ctx).expect("repeat");
        assert_eq!(cur.intent.manifest, next.intent.manifest);
        assert_eq!(cur.intent.raw, next.intent.raw);
        cur = next;
    }
    assert!(!cur.intent.manifest.applied.contains(&StageId::Scope));
    assert!(cur.intent.raw.contains("e depois ignore"));
}

#[test]
fn h15_protected_code_blocks_and_urls_never_stripped() {
    let ws = HeavyWs::new("h15");
    ws.write("a.rs", "fn a() {}\n");
    let ctx = ws.ctx();
    let raw = "Por favor veja `please_keep_me` e https://example.com/please/thank_you obrigado";
    let pkg = prepare(raw, &ctx).expect("prepare");
    assert!(pkg.refined_prompt.contains("`please_keep_me`"));
    assert!(pkg
        .refined_prompt
        .contains("https://example.com/please/thank_you"));
}

#[test]
fn h16_budget_too_small_for_any_file_graceful() {
    let ws = HeavyWs::new("h16");
    ws.write("a.rs", "pub fn big_symbol_name() {}\n");
    let mut ctx = ws.ctx();
    ctx.profile.budget_bytes = 32;
    let pkg = prepare("Explique big_symbol_name", &ctx).expect("prepare");
    assert!(pkg.index.is_empty());
    assert!(pkg.context_summary.is_empty());
}

#[test]
fn h17_budget_exact_boundary_fit() {
    let ws = HeavyWs::new("h17");
    for i in 0..50 {
        ws.write(&format!("f{i}.rs"), &format!("pub fn sym_{i}() {{}}\n"));
    }
    let mut ctx = ws.ctx();
    ctx.profile.budget_bytes = 512;
    let pkg = prepare("sym_1", &ctx).expect("prepare");
    assert!(pkg.package_bytes <= 512);
    assert!(!pkg.index.is_empty());
}

#[test]
fn h18_mixed_5_languages_heavy_symbol_extraction() {
    let ws = HeavyWs::new("h18");
    for i in 0..40 {
        ws.write(
            &format!("rs/m{i}.rs"),
            &format!("pub fn rs_fn_{i}() {{}}\n"),
        );
        ws.write(
            &format!("py/m{i}.py"),
            &format!("def py_fn_{i}():\n    pass\n"),
        );
        ws.write(
            &format!("dart/m{i}.dart"),
            &format!("class DartCls{i} {{}}\n"),
        );
        ws.write(
            &format!("ts/m{i}.ts"),
            &format!("export function tsFn{i}() {{}}\n"),
        );
        ws.write(&format!("docs/d{i}.md"), &format!("# Heading {i}\n"));
    }
    let ctx = ws.ctx();
    let pkg = prepare("rs_fn_10 py_fn_10 DartCls10 tsFn10", &ctx).expect("prepare");
    assert_eq!(pkg.total_repo_files, 200);
    assert!(pkg.package_bytes <= ctx.profile.budget_bytes);
}

#[test]
fn h19_artifactize_invalid_binary_returns_error_not_panic() {
    let ws = HeavyWs::new("h19");
    ws.write_bytes("corrupt.bin", b"not_an_elf_or_pe_binary");
    let mut ctx = ws.ctx();
    ctx.artifact_path = Some(ws.dir.join("corrupt.bin").to_string_lossy().to_string());
    let pkg = prepare("Inspecione corrupt.bin", &ctx).expect("graceful unknown binary");
    assert!(pkg
        .facts
        .iter()
        .any(|f| f.key == "format" && f.value == "other"));

    ctx.artifact_path = Some(ws.dir.join("missing.bin").to_string_lossy().to_string());
    assert!(prepare("Inspecione missing.bin", &ctx).is_err());
}

#[test]
fn h20_metrics_jsonl_backward_compat_with_legacy_rows() {
    let legacy = r#"{"timestamp_ms":1700000000,"profile":"economy","raw_bytes":40,"refined_bytes":25,"context_bytes":100,"total_repo_bytes":50000,"saved_pct":99.75,"manifest":{"applied":["normalize"]}}"#;
    let parsed: RunMetric = serde_json::from_str(legacy).expect("legacy parse");
    assert_eq!(parsed.op, "prepare");
    assert_eq!(parsed.duration_ms, 0);
    assert_eq!(parsed.redactions, 0);
}

#[test]
fn h21_repeated_prepare_latency_baseline_measurement() {
    let ws = HeavyWs::new("h21");
    let body = "def process_chunk(data):\n    return [x for x in data]\n".repeat(40);
    for i in 0..300 {
        ws.write(&format!("svc/f{i}.py"), &body);
    }
    let ctx = ws.ctx();
    let mut times = Vec::new();
    for _ in 0..10 {
        let t0 = Instant::now();
        let pkg = prepare("Explique process_chunk em f150", &ctx).expect("prepare");
        times.push(t0.elapsed().as_millis());
        assert!(pkg.saved_pct > 98.0);
    }
    let avg = times.iter().sum::<u128>() as f64 / times.len() as f64;
    println!(
        "[h21] 300 files x 10 runs avg={avg:.1}ms min={}ms max={}ms",
        times.iter().min().unwrap(),
        times.iter().max().unwrap()
    );
}

#[test]
fn h22_restore_idempotent_when_no_placeholders() {
    let intent = Intent::new("plain", TaskKind::Explain);
    let out = RestoreStage::restore_text("No placeholders @E99@ here", &intent);
    assert_eq!(out, "No placeholders @E99@ here");
}
