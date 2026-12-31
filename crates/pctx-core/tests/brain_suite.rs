use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use pctx_core::brain::hook::{
    compact_git_snapshot, evaluate_browser_guard, evaluate_cmd_guard, evaluate_read_guard,
    is_valid_project_root, run_checkpoint, run_post_edit, run_session_start,
    run_session_start_hook,
};
use pctx_core::brain::store::{format_recall_compact, BrainStore, RecallKind, RememberInput};
use pctx_core::core::ports::{TiktokenTokenizer, Tokenizer};
use pctx_core::mcp::{dispatch_tool, tool_schemas, McpProfile};

struct TempWorkspace {
    path: PathBuf,
}

impl TempWorkspace {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("pctx_{prefix}_{nanos}"));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn incremental_indexing_covers_py_dart_js_rs_and_skips_ignored() {
    let ws = TempWorkspace::new("langs");
    ws.write(
        "app.py",
        "class AuthService:\n    def verify_session_token(self, token: str) -> bool:\n        return True\n",
    );
    ws.write(
        "lib/main.dart",
        "class TupiLessonCard {\n  void startPractice() {}\n}\n",
    );
    ws.write(
        "web/client.js",
        "export function dispatchAgentTask(payload) { return payload; }\n",
    );
    ws.write(
        "src/core.rs",
        "pub struct BrainEngine;\npub fn compute_bm25_rank() -> f64 { 1.0 }\n",
    );
    ws.write(
        "node_modules/ignored.js",
        "export function shouldNotBeIndexed() {}\n",
    );
    ws.write(".dart_tool/generated.dart", "class GeneratedIgnored {}\n");

    let mut store = BrainStore::open(&ws.path).unwrap();
    let stats1 = store.index_workspace().unwrap();
    assert_eq!(stats1.total_files, 4);
    assert_eq!(stats1.reindexed_files, 4);
    assert!(stats1.symbols_indexed >= 4);

    // Second run should be a no-op
    let stats2 = store.index_workspace().unwrap();
    assert_eq!(stats2.reindexed_files, 0);

    // Verify all 4 languages are searchable
    assert!(!store
        .recall("verify_session_token", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
    assert!(!store
        .recall("TupiLessonCard", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
    assert!(!store
        .recall("dispatchAgentTask", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
    assert!(!store
        .recall("compute_bm25_rank", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
    assert!(store
        .recall("shouldNotBeIndexed", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
    assert!(store
        .recall("GeneratedIgnored", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());

    // Incremental single-file update
    ws.write(
        "app.py",
        "class AuthService:\n    def refresh_oauth_token(self) -> str:\n        return 'ok'\n",
    );
    assert!(store.index_file(&ws.path.join("app.py")).unwrap());
    assert!(!store
        .recall("refresh_oauth_token", RecallKind::Symbol, 5, true)
        .unwrap()
        .symbols
        .is_empty());
}

#[test]
fn memory_and_symbol_ranking_stay_strictly_separated() {
    let ws = TempWorkspace::new("separation");
    let mut py = String::new();
    for i in 0..25 {
        py.push_str(&format!(
            "def validate_session_token_{i}(tok):\n    return tok\n\n"
        ));
    }
    ws.write("auth.py", &py);

    let mut store = BrainStore::open(&ws.path).unwrap();
    store.index_workspace().unwrap();
    store
        .remember(RememberInput {
            workspace: ws.path.to_string_lossy().to_string(),
            session_id: "s1".to_string(),
            category: "decision".to_string(),
            title: "Session token rotation".to_string(),
            summary: "Use short-lived session token with sliding refresh".to_string(),
            related_files: vec!["auth.py".to_string()],
        })
        .unwrap();

    let res = store
        .recall("session token", RecallKind::Both, 5, true)
        .unwrap();
    assert_eq!(res.memories.len(), 1);
    assert_eq!(res.memories[0].title, "Session token rotation");
    assert_eq!(res.symbols.len(), 5);

    let compact = format_recall_compact(&res);
    assert!(compact.contains("## Memories"));
    assert!(compact.contains("## Symbols"));
}

#[test]
fn detects_stale_memory_after_related_file_changes() {
    let ws = TempWorkspace::new("stale");
    ws.write("src/lib.rs", "pub fn alpha() -> i32 { 1 }\n");

    let mut store = BrainStore::open(&ws.path).unwrap();
    store
        .remember(RememberInput {
            workspace: ws.path.to_string_lossy().to_string(),
            session_id: "s1".to_string(),
            category: "architecture".to_string(),
            title: "Alpha contract".to_string(),
            summary: "alpha returns 1".to_string(),
            related_files: vec!["src/lib.rs".to_string()],
        })
        .unwrap();

    let fresh = store.recall("Alpha", RecallKind::Memory, 5, true).unwrap();
    assert_eq!(fresh.memories.len(), 1);
    assert!(fresh.memories[0].stale_reasons.is_empty());

    // Modify file (and sleep briefly or change size so mtime/size/hash definitely differ)
    ws.write(
        "src/lib.rs",
        "pub fn alpha() -> i32 { 42 }\npub fn beta() {}\n",
    );

    let stale = store.recall("Alpha", RecallKind::Memory, 5, true).unwrap();
    assert_eq!(stale.memories.len(), 1);
    assert!(!stale.memories[0].stale_reasons.is_empty());
    assert!(stale.memories[0].stale_reasons[0].contains("src/lib.rs alterado"));

    let filtered = store.recall("Alpha", RecallKind::Memory, 5, false).unwrap();
    assert!(filtered.memories.is_empty());
}

#[test]
fn hook_contracts_read_guard_post_edit_checkpoint_and_session_start() {
    let ws = TempWorkspace::new("hooks");
    ws.write(".git/HEAD", "ref: refs/heads/main\n");
    let big_content = (0..450).map(|i| format!("line_{i}\n")).collect::<String>();
    ws.write("big.py", &big_content);
    ws.write("small.py", "def ok():\n    return 1\n");

    // 1. Read guard blocks blind dump > 400 lines (both agy-fast & Antigravity native format)
    let big_path = ws.path.join("big.py").to_string_lossy().to_string();
    let deny = evaluate_read_guard(
        &json!({
            "tool_name": "read_file",
            "tool_input": { "Path": big_path }
        }),
        400,
    );
    assert!(deny.is_some());
    assert_eq!(deny.unwrap()["decision"], "deny");

    let deny_native = evaluate_read_guard(
        &json!({
            "toolCall": { "name": "view_file", "args": { "AbsolutePath": big_path } }
        }),
        400,
    );
    assert!(deny_native.is_some());
    assert_eq!(deny_native.unwrap()["decision"], "deny");

    // 2. Read guard allows explicit StartLine/EndLine
    let allow_ranged = evaluate_read_guard(
        &json!({
            "toolCall": { "name": "view_file", "args": { "AbsolutePath": big_path, "StartLine": 1, "EndLine": 100 } }
        }),
        400,
    );
    assert!(allow_ranged.is_none());

    // 3. Post-edit hook via Antigravity native JSON stdin (replace_file_content / TargetFile)
    let small_path = ws.path.join("small.py").to_string_lossy().to_string();
    let updated = run_post_edit(
        &ws.path,
        None,
        Some(&json!({
            "cwd": ws.path.to_string_lossy(),
            "toolCall": { "name": "replace_file_content", "args": { "TargetFile": small_path } }
        })),
    )
    .unwrap();
    assert_eq!(updated, 1);

    // 4. Checkpoint & deduplication
    let id1 = run_checkpoint(
        &ws.path,
        "checkpoint",
        Some(&json!({
            "conversationId": "s1",
            "summary": "Finished auth refactor",
            "files": ["small.py"]
        })),
        3,
    )
    .unwrap();
    let id2 = run_checkpoint(
        &ws.path,
        "checkpoint",
        Some(&json!({
            "conversationId": "s1",
            "summary": "Finished auth refactor",
            "files": ["small.py"]
        })),
        3,
    )
    .unwrap();
    assert_eq!(id1, id2);

    // 5. Session start briefing within budget & Antigravity injectSteps JSON
    let briefing = run_session_start(&ws.path, 400).unwrap();
    assert!(briefing.contains("[pctx brain | workspace="));
    assert!(briefing.contains("Finished auth refactor"));
    assert!(briefing.len() <= 1700);

    let hook_out = run_session_start_hook(&ws.path, 400).unwrap();
    assert!(hook_out["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap()
        .contains("[pctx brain | workspace="));
}

#[test]
fn browser_guard_blocks_large_scripts_and_heavy_models() {
    let small_js = "() => ({ url: location.href })";
    assert!(evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "mcp_chrome_devtools_evaluate_script",
                "args": { "function": small_js }
            }
        }),
        4096
    )
    .is_none());

    let big_js = "x".repeat(4200);
    let deny_js = evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "mcp_chrome_devtools_evaluate_script",
                "args": { "function": big_js }
            }
        }),
        4096,
    )
    .unwrap();
    assert_eq!(deny_js["decision"], "deny");

    let deny_model = evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "invoke_subagent",
                "args": { "TypeName": "browser", "Model": "flash", "Prompt": "open colab" }
            }
        }),
        4096,
    )
    .unwrap();
    assert_eq!(deny_model["decision"], "deny");

    let deny_wait = evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "mcp_chrome_devtools_wait_for",
                "args": { "timeout": 45000 }
            }
        }),
        4096,
    )
    .unwrap();
    assert_eq!(deny_wait["decision"], "deny");

    assert!(evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "invoke_subagent",
                "args": { "TypeName": "browser", "Model": "Gemini Helium (Low)", "Prompt": "open colab" }
            }
        }),
        4096,
    )
    .is_none());

    assert!(evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "invoke_subagent",
                "args": { "TypeName": "browser", "Model": "Gemini Helium (Medium)", "Prompt": "open colab" }
            }
        }),
        4096,
    )
    .is_none());

    // wait_for cap: 8 allowed, 9th denied
    let wf_session = format!("wf_test_{}", std::process::id());
    for i in 1..=8 {
        assert!(
            evaluate_browser_guard(
                &json!({
                    "conversationId": wf_session,
                    "toolCall": {
                        "name": "mcp_chrome_devtools_wait_for",
                        "args": { "timeout": 5000 }
                    }
                }),
                4096,
            )
            .is_none(),
            "wait_for #{i} should be allowed"
        );
    }
    let deny_wf9 = evaluate_browser_guard(
        &json!({
            "conversationId": wf_session,
            "toolCall": {
                "name": "mcp_chrome_devtools_wait_for",
                "args": { "timeout": 5000 }
            }
        }),
        4096,
    )
    .unwrap();
    assert_eq!(deny_wf9["decision"], "deny");

    // Circuit-breaker: 2 consecutive Chrome errors block subsequent calls
    let cb_session = format!("cb_test_{}", std::process::id());
    let cb_payload = json!({
        "conversationId": cb_session,
        "toolCall": {
            "name": "mcp_chrome_devtools_evaluate_script",
            "args": { "function": "() => 1" }
        }
    });
    pctx_core::brain::hook::record_browser_tool_outcome(
        &cb_payload,
        Some("Could not connect to Chrome"),
    );
    assert!(evaluate_browser_guard(&cb_payload, 4096).is_none());
    pctx_core::brain::hook::record_browser_tool_outcome(
        &cb_payload,
        Some("context deadline exceeded"),
    );
    let deny_cb = evaluate_browser_guard(&cb_payload, 4096).unwrap();
    assert_eq!(deny_cb["decision"], "deny");

    // Clean up temp hook state files
    let _ = std::fs::remove_file(
        std::env::temp_dir().join(format!("pctx_hook_state_{wf_session}.json")),
    );
    let _ = std::fs::remove_file(
        std::env::temp_dir().join(format!("pctx_hook_state_{cb_session}.json")),
    );

    // agy-fast cwd guard
    let deny_cwd = pctx_core::brain::hook::evaluate_agy_fast_cwd_guard(&json!({
        "toolCall": {
            "name": "mcp_agy-fast_fast_batch_search",
            "args": { "queries": [] }
        }
    }))
    .unwrap();
    assert_eq!(deny_cwd["decision"], "deny");
    assert!(pctx_core::brain::hook::evaluate_agy_fast_cwd_guard(&json!({
        "toolCall": {
            "name": "mcp_agy-fast_fast_batch_search",
            "args": { "cwd": "C:/repo", "queries": [] }
        }
    }))
    .is_none());

    assert!(evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "invoke_subagent",
                "args": {
                    "TypeName": "browser",
                    "Model": "inherit",
                    "Prompt": "[allow-heavy-model] complex visual flow"
                }
            }
        }),
        4096,
    )
    .is_none());
}

#[test]
fn read_guard_includes_ast_outline_and_cmd_guard_blocks_dumps() {
    let ws = TempWorkspace::new("guards_v3");
    let mut big_rs = String::new();
    big_rs.push_str("pub fn alpha_entry() {}\n");
    for i in 0..300 {
        big_rs.push_str(&format!("// line {i}\n"));
    }
    big_rs.push_str("pub fn omega_exit() {}\n");
    ws.write("src/big.rs", &big_rs);
    let path = ws.path.join("src/big.rs").to_string_lossy().to_string();

    let deny = evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": path } } }),
        250,
    )
    .unwrap();
    assert_eq!(deny["decision"], "deny");
    let reason = deny["reason"].as_str().unwrap();
    assert!(reason.contains("alpha_entry"));
    assert!(reason.contains("omega_exit"));

    let deny_cmd = evaluate_cmd_guard(&json!({
        "toolCall": { "name": "run_command", "args": { "CommandLine": "Get-Content foo.log" } }
    }))
    .unwrap();
    assert_eq!(deny_cmd["decision"], "deny");

    assert!(evaluate_cmd_guard(&json!({
        "toolCall": { "name": "run_command", "args": { "CommandLine": "Get-Content foo.log -Tail 40" } }
    }))
    .is_none());

    assert!(evaluate_cmd_guard(&json!({
        "toolCall": { "name": "run_command", "args": { "CommandLine": "git diff" } }
    }))
    .is_some());
    assert!(evaluate_cmd_guard(&json!({
        "toolCall": { "name": "run_command", "args": { "CommandLine": "git diff --stat" } }
    }))
    .is_none());

    // Sensitive files blocked with and without line ranges; templates allowed
    for secret in [
        ".env",
        ".env.local",
        ".npmrc",
        ".netrc",
        "id_rsa",
        "id_ed25519",
        "id_dsa",
        "id_ecdsa",
        "server.key",
        "cert.pem",
        "bundle.p12",
        "store.pfx",
        "app.jks",
        "release.keystore",
    ] {
        ws.write(secret, "SECRET=1\n");
        let sp = ws.path.join(secret).to_string_lossy().to_string();
        assert_eq!(
            evaluate_read_guard(
                &json!({ "toolCall": { "name": "read_file", "args": { "Path": sp } } }),
                250
            )
            .unwrap()["decision"],
            "deny",
            "expected deny for {secret}"
        );
        assert_eq!(
            evaluate_read_guard(
                &json!({ "toolCall": { "name": "read_file", "args": { "Path": sp, "StartLine": 1, "EndLine": 10 } } }),
                250
            )
            .unwrap()["decision"],
            "deny",
            "expected deny with range for {secret}"
        );
    }
    // Windows ADS suffix and trailing dot/space on sensitive filename
    let ads_path = format!("{}\\server.key::$DATA", ws.path.to_string_lossy());
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": ads_path } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );
    let trail_path = format!("{}\\server.key. ", ws.path.to_string_lossy());
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": trail_path } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );

    // Oversized file (>2MB) denied before full read; binary 1-line dump denied
    let huge_path = ws.path.join("huge.log");
    fs::write(&huge_path, vec![b'x'; 2 * 1024 * 1024 + 16]).unwrap();
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": huge_path.to_string_lossy().to_string() } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );
    let bin_path = ws.path.join("blob.dat");
    fs::write(&bin_path, [b'A', 0u8, b'B', b'C']).unwrap();
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": bin_path.to_string_lossy().to_string() } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );
    // Safe env templates allowed
    for safe_env in [".env.example", ".env.sample", ".env.template"] {
        ws.write(safe_env, "FOO=bar\n");
        let sp = ws.path.join(safe_env).to_string_lossy().to_string();
        assert!(
            evaluate_read_guard(
                &json!({ "toolCall": { "name": "read_file", "args": { "Path": sp } } }),
                250
            )
            .is_none(),
            "expected allow for template {safe_env}"
        );
    }

    // Exact cap lines with trailing newline must be allowed (no off-by-one)
    let exact_cap: String = (0..250).map(|i| format!("line {i}\n")).collect();
    ws.write("exact_250.txt", &exact_cap);
    let exact_path = ws.path.join("exact_250.txt").to_string_lossy().to_string();
    assert!(evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": exact_path } } }),
        250
    )
    .is_none());

    // Missing file allowed (no crash)
    let missing = ws
        .path
        .join("does_not_exist.rs")
        .to_string_lossy()
        .to_string();
    assert!(evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": missing } } }),
        250
    )
    .is_none());

    // Oversized range bypass blocked (message mentions cap 250); valid <= cap allowed
    let deny_range = evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "StartLine": 1, "EndLine": 500 } } }),
        250,
    )
    .unwrap();
    assert_eq!(deny_range["decision"], "deny");
    let rr = deny_range["reason"].as_str().unwrap();
    assert!(rr.contains("alpha_entry"));
    assert!(rr.contains("<= 250"));
    assert!(evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "StartLine": 1, "EndLine": 200 } } }),
        250,
    )
    .is_none());
    // StartLine=0 normalized cleanly; EndLine < StartLine denied; EndLine-only > cap denied
    assert!(evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "StartLine": 0, "EndLine": 50 } } }),
        250,
    )
    .is_none());
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "StartLine": 100, "EndLine": 50 } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "StartLine": 1 } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );
    assert_eq!(
        evaluate_read_guard(
            &json!({ "toolCall": { "name": "read_file", "args": { "Path": path, "EndLine": 290 } } }),
            250
        )
        .unwrap()["decision"],
        "deny"
    );

    // Dart >250 lines returns AST outline with real symbols
    let mut big_dart = String::from("class VoiceEngine {\n  void synthesize() {}\n");
    for i in 0..280 {
        big_dart.push_str(&format!("  // line {i}\n"));
    }
    big_dart.push_str("}\n");
    ws.write("lib/voice.dart", &big_dart);
    let dart_path = ws.path.join("lib/voice.dart").to_string_lossy().to_string();
    let deny_dart = evaluate_read_guard(
        &json!({ "toolCall": { "name": "read_file", "args": { "Path": dart_path } } }),
        250,
    )
    .unwrap();
    assert_eq!(deny_dart["decision"], "deny");
    let dart_reason = deny_dart["reason"].as_str().unwrap();
    assert!(dart_reason.contains("Outline:"));
    assert!(dart_reason.contains("VoiceEngine"));
    assert!(dart_reason.contains("synthesize"));

    // cmd-guard: segment-aware checks, aliases, git.exe, bypass resistance, no false positives
    for blocked in [
        "git show 0d327f6:backend/script.py",
        "git.exe show 0d327f6:backend/script.py",
        "git show 0d327f6:backend/script.py 2>&1",
        "git show 0d327f6:backend/script.py; echo --stat",
        "echo \"a>b\"; git show 0d327f6:backend/script.py",
        "git show 0d327f6:backend/script.py | Select-Object -Skip 10",
        "gc foo.log",
        "cat foo.log",
        "type foo.log",
        "echo ok;get-content foo.log",
        "echo \"C:\\dir\\\"; git show 0d327f6:backend/script.py",
        "cat report--format.txt",
        "git diff -U3",
        "git diff --cached --no-color",
    ] {
        assert_eq!(
            evaluate_cmd_guard(&json!({
                "toolCall": { "name": "run_command", "args": { "CommandLine": blocked } }
            }))
            .unwrap()["decision"],
            "deny",
            "expected cmd-guard deny for: {blocked}"
        );
    }
    for allowed in [
        "git show 0d327f6:backend/script.py | Select-Object -First 80",
        "git show --stat 0d327f6",
        "git -C C:\\repo show HEAD",
        "git show 0d327f6:backend/script.py > out.txt",
        "git commit -m \"show a:b\"",
        "echo '{\"CommandLine\":\"git show 0d327f6:a.py\"}'",
    ] {
        assert!(
            evaluate_cmd_guard(&json!({
                "toolCall": { "name": "run_command", "args": { "CommandLine": allowed } }
            }))
            .is_none(),
            "expected cmd-guard allow for: {allowed}"
        );
    }

    // Non-git temp dir returns empty snapshot safely
    assert!(compact_git_snapshot(&ws.path).is_empty());
}

#[test]
fn mcp_recall_and_remember_require_valid_workspace() {
    let ws = TempWorkspace::new("mcp_ws");
    ws.write(".git/HEAD", "ref: refs/heads/main\n");
    ws.write(
        "src/lib.rs",
        "pub fn verify_workspace_param() -> bool { true }\n",
    );

    let rules_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules");
    let bogus_default = std::env::temp_dir();

    // Missing workspace -> explicit error
    let err_recall = dispatch_tool(
        "pctx_recall",
        &json!({ "query": "verify_workspace_param" }),
        &bogus_default,
        &rules_dir,
    );
    let err_recall_txt = err_recall["content"][0]["text"].as_str().unwrap();
    assert!(err_recall_txt.starts_with("error: 'workspace' is required"));

    let err_rem = dispatch_tool(
        "pctx_remember",
        &json!({ "category": "decision", "title": "t", "summary": "s" }),
        &bogus_default,
        &rules_dir,
    );
    let err_rem_txt = err_rem["content"][0]["text"].as_str().unwrap();
    assert!(err_rem_txt.starts_with("error: 'workspace' is required"));

    // Explicit valid workspace -> succeeds
    let ws_str = ws.path.to_string_lossy().to_string();
    let ok_rem = dispatch_tool(
        "pctx_remember",
        &json!({
            "workspace": ws_str,
            "category": "decision",
            "title": "Workspace required",
            "summary": "MCP tools always require explicit workspace",
            "related_files": ["src/lib.rs"]
        }),
        &bogus_default,
        &rules_dir,
    );
    assert!(ok_rem["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("\"ok\":true"));

    let ok_rec = dispatch_tool(
        "pctx_recall",
        &json!({
            "workspace": ws_str,
            "query": "verify_workspace_param",
            "kind": "both"
        }),
        &bogus_default,
        &rules_dir,
    );
    let rec_txt = ok_rec["content"][0]["text"].as_str().unwrap();
    assert!(rec_txt.contains("verify_workspace_param"));
}

#[test]
fn non_project_directory_is_skipped_without_creating_pctx_dir() {
    let non_ws = TempWorkspace::new("nonproject");
    non_ws.write("random_note.txt", "hello");
    assert!(!is_valid_project_root(&non_ws.path));

    let out = run_session_start_hook(&non_ws.path, 400).unwrap();
    assert_eq!(out, json!({}));
    assert!(!non_ws.path.join(".pctx").exists());
}

#[test]
fn minimal_mcp_schema_is_under_1500_tokens() {
    let schemas = tool_schemas(McpProfile::Minimal);
    let raw = serde_json::to_string(&schemas).unwrap();
    let tok = TiktokenTokenizer::try_new().unwrap();
    let tokens = tok.count_tokens(&raw);
    assert!(
        tokens < 1500,
        "minimal MCP schema too large: {tokens} tokens"
    );
}

#[test]
fn edit_file_retry_guard_and_case_insensitive_override() {
    // [ALLOW-HEAVY-MODEL] uppercase must override browser model block
    assert!(evaluate_browser_guard(
        &json!({
            "toolCall": {
                "name": "invoke_subagent",
                "args": {
                    "TypeName": "browser",
                    "Model": "gemini-4-neon-high",
                    "Prompt": "need vision [ALLOW-HEAVY-MODEL]"
                }
            }
        }),
        4096,
    )
    .is_none());

    // edit_file retry guard triggers on 2nd consecutive target content not found on same file
    let sid = format!("edit_retry_{}", std::process::id());
    let payload = json!({
        "conversationId": sid,
        "toolCall": { "name": "edit_file", "args": { "Path": "src/main.rs" } }
    });
    assert!(pctx_core::brain::hook::record_edit_file_outcome(
        &payload,
        Some("src/main.rs"),
        Some("target content not found in file"),
    )
    .is_none());
    let hint = pctx_core::brain::hook::record_edit_file_outcome(
        &payload,
        Some("src/main.rs"),
        Some("target content not found in file"),
    )
    .unwrap();
    assert!(hint["additionalContext"]
        .as_str()
        .unwrap()
        .contains("apply_edits"));
    // Reset on success
    assert!(
        pctx_core::brain::hook::record_edit_file_outcome(&payload, Some("src/main.rs"), None)
            .is_none()
    );
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!("pctx_hook_state_{sid}.json")));
}
