use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use pctx_core::context::{expand_file, load_profile, log_restore_metric, prepare};
use pctx_core::stages::restore::RestoreStage;
use pctx_core::types::{Ctx, Intent, RunMetric, StageId, TaskKind};

struct TempWs {
    dir: PathBuf,
}

impl TempWs {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pctx_test_{name}_{nanos}"));
        fs::create_dir_all(&dir).expect("create temp ws");
        Self { dir }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(p, body).expect("write file");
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

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn t01_filler_removal_pt_and_en() {
    let ws = TempWs::new("t01");
    ws.write("src/app.rs", "pub fn run() {}\n");
    let ctx = ws.ctx();
    let raw = "Por favor, eu queria saber se voce poderia explicar `src/app.rs`, muito obrigado!";
    let pkg = prepare(raw, &ctx).expect("prepare");
    assert!(pkg.refined_prompt.len() < raw.len());
    let low = pkg.refined_prompt.to_lowercase();
    assert!(!low.contains("por favor"));
    assert!(!low.contains("muito obrigado"));
    assert!(low.contains("src/app.rs"));
}

#[test]
fn t02_deentity_masks_secrets_and_restores_exact() {
    let ws = TempWs::new("t02");
    ws.write("config.py", "def load_cfg():\n    return True\n");
    let ctx = ws.ctx();
    let raw = "Audit `config.py` using sk-TopSecretKey1234567890, Bearer tok_9876543210abcdef and ops@tupilingo.dev";
    let pkg = prepare(raw, &ctx).expect("prepare");
    assert!(!pkg.refined_prompt.contains("sk-TopSecretKey1234567890"));
    assert!(!pkg.refined_prompt.contains("tok_9876543210abcdef"));
    assert!(!pkg.refined_prompt.contains("ops@tupilingo.dev"));
    assert_eq!(pkg.placeholders.len(), 3);

    let mut intent = Intent::new("", TaskKind::Audit);
    intent.placeholders = pkg.placeholders.clone();
    let restored = RestoreStage::restore_text(&pkg.refined_prompt, &intent);
    assert!(restored.contains("sk-TopSecretKey1234567890"));
    assert!(restored.contains("Bearer tok_9876543210abcdef"));
    assert!(restored.contains("ops@tupilingo.dev"));
}

#[test]
fn t03_budget_cap_never_exceeded() {
    let ws = TempWs::new("t03");
    let filler_body = "def handler():\n    return {'ok': True}\n".repeat(80);
    for i in 0..60 {
        ws.write(&format!("mod_{i}/service_{i}.py"), &filler_body);
    }
    let ctx = ws.ctx();
    let pkg = prepare("Explique service_5", &ctx).expect("prepare");
    assert!(pkg.total_repo_bytes > 150_000);
    assert!(pkg.package_bytes <= ctx.profile.budget_bytes);
    assert!(
        pkg.saved_pct >= 95.0,
        "expected >= 95% saved, got {}",
        pkg.saved_pct
    );
}

#[test]
fn t04_symbol_extraction_multi_language() {
    let ws = TempWs::new("t04");
    ws.write(
        "a.rs",
        "pub async fn compile_ctx() {}\npub struct CoreEngine {}\n",
    );
    ws.write(
        "b.py",
        "class RagIndexer:\n    async def query_docs(self):\n        pass\n",
    );
    ws.write("c.dart", "class TupiLessonCard {}\nvoid renderCard() {}\n");
    ws.write(
        "d.ts",
        "export async function fetchLesson() {}\nexport interface LessonDto {}\n",
    );
    ws.write("README.md", "# TupiLingo Core\n## Architecture\n");

    let ctx = ws.ctx();
    let pkg = prepare("compile_ctx RagIndexer TupiLessonCard fetchLesson", &ctx).expect("prepare");
    let joined = pkg.context_summary;
    assert!(joined.contains("compile_ctx@L1"));
    assert!(joined.contains("CoreEngine@L2"));
    assert!(joined.contains("RagIndexer@L1"));
    assert!(joined.contains("TupiLessonCard@L1"));
    assert!(joined.contains("fetchLesson@L1"));
    assert!(joined.contains("TupiLingo Core@L1"));
}

#[test]
fn t05_relevance_ranking_prioritizes_target_file() {
    let ws = TempWs::new("t05");
    for i in 0..18 {
        ws.write(
            &format!("noise/file_{i}.py"),
            "def unrelated():\n    pass\n",
        );
    }
    ws.write(
        "ai/rag_service.py",
        "class RagService:\n    def embed_query(self):\n        return []\n",
    );
    let ctx = ws.ctx();
    let pkg = prepare("Como funciona rag_service embed_query?", &ctx).expect("prepare");
    assert!(!pkg.index.is_empty());
    assert_eq!(pkg.index[0].path, "ai/rag_service.py");
}

#[test]
fn t06_expand_file_slices_exact_line_range() {
    let ws = TempWs::new("t06");
    let lines: Vec<String> = (1..=100).map(|i| format!("line_{i} = {i}")).collect();
    ws.write("big.py", &lines.join("\n"));
    let slice = expand_file(&ws.dir, "big.py", 10, 5).expect("expand");
    assert!(slice.starts_with("10: line_10 = 10"));
    assert!(slice.contains("14: line_14 = 14"));
    assert!(!slice.contains("15: line_15"));
    assert_eq!(slice.lines().count(), 5);
}

#[test]
fn t07_strict_profile_applies_scope_and_contract() {
    let ws = TempWs::new("t07");
    ws.write("main.rs", "fn main() {}\n");
    let mut ctx = ws.ctx();
    ctx.profile.active_profile = "strict".to_string();
    ctx.profile.min_prompt_chars_for_contract = 20;

    let long_prompt = "Analise main.rs detalhadamente; depois verifique todas as outras pastas; e finalmente gere um relatório completo.";
    let pkg = prepare(long_prompt, &ctx).expect("prepare");
    assert!(pkg.refined_prompt.contains(&ctx.profile.contract_header));
    assert!(pkg
        .refined_prompt
        .contains("depois verifique todas as outras pastas"));
    assert!(pkg
        .refined_prompt
        .contains("e finalmente gere um relatório completo"));

    let raw_metrics =
        fs::read_to_string(ws.dir.join("runs").join("metrics.jsonl")).expect("metrics");
    let m: RunMetric = serde_json::from_str(raw_metrics.lines().last().unwrap()).expect("parse");
    assert!(!m.manifest.applied.contains(&StageId::Scope));
    assert!(m.manifest.applied.contains(&StageId::Contract));
}

#[test]
fn t08_contract_respects_min_prompt_chars_threshold() {
    let ws = TempWs::new("t08");
    ws.write("lib.rs", "pub fn ok() {}\n");
    let ctx = ws.ctx();

    let short_pkg = prepare("Explique lib.rs", &ctx).expect("short");
    assert!(!short_pkg
        .refined_prompt
        .contains(&ctx.profile.contract_header));

    let long_prompt = "Explique lib.rs ".repeat(20);
    let long_pkg = prepare(&long_prompt, &ctx).expect("long");
    assert!(long_pkg
        .refined_prompt
        .contains(&ctx.profile.contract_header));
}

#[test]
fn t09_artifactize_extracts_binary_facts_without_prose() {
    let ws = TempWs::new("t09");
    ws.write("lib.rs", "pub fn ok() {}\n");
    let mut ctx = ws.ctx();
    let exe = std::env::current_exe().expect("current exe");
    ctx.artifact_path = Some(exe.to_string_lossy().to_string());

    let pkg = prepare("Inspecione o binário", &ctx).expect("prepare");
    let keys: Vec<&str> = pkg.facts.iter().map(|f| f.key.as_str()).collect();
    assert!(keys.contains(&"format"));
    assert!(keys.contains(&"arch"));
    assert!(keys.contains(&"sections"));
    assert!(keys.contains(&"imports"));
}

#[test]
fn t10_metrics_jsonl_records_telemetry_and_dashboard_compat() {
    let ws = TempWs::new("t10");
    ws.write("core.rs", "pub fn process() {}\n");
    let ctx = ws.ctx();

    let _ = prepare("Explique core.rs com sk-SecretToken1234567890", &ctx).expect("prepare");
    let _ = expand_file(&ws.dir, "core.rs", 1, 1).expect("expand");
    log_restore_metric(&ws.dir, &ctx.profile.active_profile, 32, 48, 1, 2);

    let raw = fs::read_to_string(ws.dir.join("runs").join("metrics.jsonl")).expect("jsonl");
    let rows: Vec<RunMetric> = raw
        .lines()
        .map(|l| serde_json::from_str::<RunMetric>(l).expect("valid RunMetric"))
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].op, "prepare");
    assert_eq!(rows[0].redactions, 1);
    assert_eq!(rows[0].selected_files, 1);
    assert_eq!(rows[1].op, "expand");
    assert_eq!(rows[2].op, "restore");
}

#[test]
fn t11_mcp_prepare_payload_is_compact_and_inline() {
    let ws = TempWs::new("t11");
    for i in 0..20 {
        let mut body = String::new();
        for j in 0..12 {
            body.push_str(&format!("pub fn func_{i}_{j}() {{}}\n"));
        }
        ws.write(&format!("src/mod_{i}.rs"), &body);
    }
    let mut ctx = ws.ctx();
    ctx.profile.budget_bytes = 2560;

    let pkg = prepare("Analise os módulos com sk-SecretToken1234567890", &ctx).expect("prepare");
    let json_str = pctx_core::mcp::format_prepare_compact(&pkg);
    assert!(
        json_str.len() <= 3500,
        "MCP prepare payload too large: {} bytes",
        json_str.len()
    );
    let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid json");
    assert!(parsed.get("refined_prompt").is_some());
    assert!(parsed.get("placeholders").is_some());
    assert!(parsed.get("saved_pct").is_some());
    assert!(parsed.get("index").is_some());
    assert!(parsed.get("context_summary").is_none());
}
