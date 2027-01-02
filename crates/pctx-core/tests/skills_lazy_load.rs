use std::path::PathBuf;

use pctx_core::mcp::{dispatch_tool, tool_schemas, McpProfile};
use pctx_core::skills::{find_builtin_reference, find_builtin_skill, format_builtin_skill_index};
use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn extract_text(val: &Value) -> &str {
    val["content"][0]["text"].as_str().unwrap_or("")
}

#[test]
fn layer0_core_skill_contains_only_minimal_pointer_without_design_leak() {
    let core_skill = std::fs::read_to_string(repo_root().join("skills/pctx/SKILL.md"))
        .expect("read skills/pctx/SKILL.md");

    // Must expose trigger + lazy-load invocation.
    assert!(core_skill.contains("ui-design"));
    assert!(core_skill.contains("pctx skill get ui-design"));
    assert!(core_skill.contains(r#"pctx_skill(action="get", id="ui-design")"#));

    // Must NOT leak Layer 1 / Layer 2 content into the default core context.
    for forbidden in [
        "Zero AI Slop",
        "Dark-First Precision",
        "Swiss / Monochrome Tech",
        "Liquid Glass / Spatial UI",
        "Squash & Stretch",
        "Hold-to-Confirm",
        "Elastic Pill",
        "R_externo = R_interno + padding",
        "#C6F432",
        "tabular-nums",
        "prefers-reduced-motion",
        "4.5:1",
        "ACESFilmicToneMapping",
        "RoomEnvironment",
        "RoundedBoxGeometry",
        "ScrollTrigger",
    ] {
        assert!(
            !core_skill.contains(forbidden),
            "Layer 0 leaked design rule '{forbidden}' into skills/pctx/SKILL.md"
        );
    }

    // Minimal Layer 0 index helper must also stay strictly lean.
    let index = format_builtin_skill_index();
    assert_eq!(index.lines().count(), 1);
    assert!(!index.contains("Dark-First Precision"));
    assert!(!index.contains("Squash & Stretch"));
}

#[test]
fn layer1_and_layer2_load_lazily_and_selectively_via_mcp() {
    let ws = repo_root();
    let rules = ws.join("rules");

    // Layer 0 via MCP list: metadata only, no body leak.
    let list_res = dispatch_tool("pctx_skill", &json!({ "action": "list" }), &ws, &rules);
    let list_text = extract_text(&list_res);
    let list_json: Value = serde_json::from_str(list_text).expect("valid JSON list");
    let arr = list_json.as_array().expect("list array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], "ui-design");
    assert!(!list_text.contains("Zero AI Slop"));
    assert!(!list_text.contains("Dark-First Precision"));

    // Layer 0 via MCP match: returns metadata pointer only on UI prompts.
    let match_res = dispatch_tool(
        "pctx_skill",
        &json!({
            "action": "match",
            "prompt": "Create a modern dark dashboard with micro-interactions"
        }),
        &ws,
        &rules,
    );
    let match_text = extract_text(&match_res);
    let match_json: Value = serde_json::from_str(match_text).expect("valid JSON match");
    assert_eq!(match_json["builtin"][0]["id"], "ui-design");
    assert!(!match_text.contains("Zero AI Slop"));
    assert!(!match_text.contains("Squash & Stretch"));

    // Layer 1 via MCP get (no ref): returns SKILL.md without bundling Layer 2 bodies.
    let l1_res = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "id": "ui-design" }),
        &ws,
        &rules,
    );
    let l1_text = extract_text(&l1_res);
    assert!(l1_text.contains("Fase 1 — Contrato Visual"));
    assert!(l1_text.contains("Fase 2 — Implementação Estrita"));
    assert!(l1_text.contains("Zero AI Slop"));
    assert!(l1_text.contains("60 / 30 / 10"));
    assert!(!l1_text.contains("Dark-First Precision"));
    assert!(!l1_text.contains("Squash & Stretch"));
    assert!(!l1_text.contains("4.5:1"));
    assert!(!l1_text.contains("prefers-reduced-motion: reduce"));

    // Layer 2 via MCP get with selective ref: returns ONLY the requested module.
    let arch_res = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "id": "ui-design", "ref": "archetypes" }),
        &ws,
        &rules,
    );
    let arch_text = extract_text(&arch_res);
    assert!(arch_text.contains("Dark-First Precision"));
    assert!(arch_text.contains("Dynamic Brand-Forward"));
    assert!(!arch_text.contains("Squash & Stretch"));
    assert!(!arch_text.contains("R_externo = R_interno + padding"));

    let motion_res = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "id": "ui-design", "ref": "references/motion-and-scroll.md" }),
        &ws,
        &rules,
    );
    let motion_text = extract_text(&motion_res);
    assert!(motion_text.contains("Squash & Stretch"));
    assert!(motion_text.contains("clip-path: inset("));
    assert!(!motion_text.contains("Dark-First Precision"));

    let cin_res = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "id": "ui-design", "ref": "cinematic-3d" }),
        &ws,
        &rules,
    );
    let cin_text = extract_text(&cin_res);
    assert!(cin_text.contains("ACESFilmicToneMapping"));
    assert!(cin_text.contains("Nano Banana 3"));
    assert!(cin_text.contains("Split 50/50"));
    assert!(cin_text.contains("Lenis"));
    assert!(cin_text.contains("IntersectionObserver"));
    assert!(!cin_text.contains("Squash & Stretch"));

    // Invalid reference returns clean error.
    let bad_res = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "id": "ui-design", "ref": "does-not-exist" }),
        &ws,
        &rules,
    );
    assert!(extract_text(&bad_res).starts_with("error:"));
}

#[test]
fn v4_mcp_schema_stays_eight_tools_and_all_refs_are_embedded() {
    let v4 = tool_schemas(McpProfile::V4);
    assert_eq!(v4.as_array().expect("v4 array").len(), 8);

    let skill = find_builtin_skill("ui-design").expect("ui-design");
    assert_eq!(skill.references.len(), 5);
    for ref_name in [
        "foundations",
        "archetypes",
        "motion-and-scroll",
        "cinematic-3d",
        "checklists",
    ] {
        let r = find_builtin_reference("ui-design", ref_name).expect("ref");
        assert!(!r.content.is_empty());
    }
}

#[test]
fn vault_coexistence_merges_dedupes_and_uses_deterministic_builtin_precedence() {
    use pctx_core::brain::store::BrainStore;
    use pctx_core::vault::sync::sync_vault;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("pctx_skill_coexist_{stamp}"));
    let ws = base.join("ws");
    let vault = base.join("vault");
    let rules = repo_root().join("rules");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("Cargo.toml"),
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(vault.join("02_skills/deploy-checklist")).unwrap();
    std::fs::create_dir_all(vault.join("02_skills/ui-design")).unwrap();

    // Unique Vault skill.
    std::fs::write(
        vault.join("02_skills/deploy-checklist/SKILL.md"),
        "---\nid: deploy-checklist\nscope: skill\nname: deploy-checklist\ntype: skill\ntriggers: [deploy, release, dashboard]\nsummary: Release checklist for production deploys\n---\n\n# Deploy Checklist\n\nVAULT_DEPLOY_BODY\n",
    )
    .unwrap();
    // Colliding Vault skill with the same ID as built-in `ui-design`.
    std::fs::write(
        vault.join("02_skills/ui-design/SKILL.md"),
        "---\nid: ui-design\nscope: skill\nname: ui-design\ntype: skill\ntriggers: [ui, design, dashboard]\nsummary: Custom vault ui-design shadow\n---\n\n# Shadow UI Design\n\nVAULT_SHADOW_BODY\n",
    )
    .unwrap();

    // Scenario A: Before Vault/DB is initialized, list/match/get still return built-in `ui-design`.
    let no_db_list = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "list", "workspace": ws }),
        &ws,
        &rules,
    );
    let no_db_arr: Value = serde_json::from_str(extract_text(&no_db_list)).unwrap();
    assert_eq!(no_db_arr.as_array().unwrap().len(), 1);
    assert_eq!(no_db_arr[0]["id"], "ui-design");
    assert_eq!(no_db_arr[0]["source"], "builtin");

    // Scenario B: Sync Vault into brain.db and set PCTX_VAULT temporarily.
    std::env::set_var("PCTX_VAULT", &vault);
    {
        let mut store = BrainStore::open(&ws).expect("open brain.db");
        sync_vault(store.conn_mut(), &vault).expect("sync vault");
    }

    // 1. list merges builtin + vault without duplicating `ui-design`.
    let merged_list = dispatch_tool(
        "pctx_skill",
        &json!({ "action": "list", "workspace": ws }),
        &ws,
        &rules,
    );
    let merged_arr: Value = serde_json::from_str(extract_text(&merged_list)).unwrap();
    let merged_items = merged_arr.as_array().unwrap();
    assert_eq!(
        merged_items.len(),
        2,
        "expected 2 unique skills: {merged_arr}"
    );
    let ui_entry = merged_items
        .iter()
        .find(|v| v["id"] == "ui-design")
        .unwrap();
    let dep_entry = merged_items
        .iter()
        .find(|v| v["id"] == "deploy-checklist")
        .unwrap();
    assert_eq!(ui_entry["source"], "builtin");
    assert_eq!(dep_entry["source"], "vault");

    // 2. match returns `ui-design` in builtin ONLY (deduped) and `deploy-checklist` in vault.
    let match_res = dispatch_tool(
        "pctx_skill",
        &json!({
            "action": "match",
            "workspace": ws,
            "prompt": "deploy dashboard design"
        }),
        &ws,
        &rules,
    );
    let match_json: Value = serde_json::from_str(extract_text(&match_res)).unwrap();
    assert_eq!(match_json["builtin"].as_array().unwrap().len(), 1);
    assert_eq!(match_json["builtin"][0]["id"], "ui-design");
    let vault_matches = match_json["vault"].as_array().unwrap();
    assert!(
        vault_matches.iter().all(|v| v["skill_id"] != "ui-design"),
        "colliding vault ui-design must be deduped: {vault_matches:?}"
    );
    assert!(
        vault_matches
            .iter()
            .any(|v| v["skill_id"] == "deploy-checklist"),
        "unique vault skill must remain visible: {vault_matches:?}"
    );

    // 3. get("ui-design") deterministically returns built-in; get("deploy-checklist") returns Vault.
    let get_ui = extract_text(&dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "workspace": ws, "id": "ui-design" }),
        &ws,
        &rules,
    ))
    .to_string();
    assert!(get_ui.contains("Zero AI Slop"));
    assert!(!get_ui.contains("VAULT_SHADOW_BODY"));

    let get_dep = extract_text(&dispatch_tool(
        "pctx_skill",
        &json!({ "action": "get", "workspace": ws, "id": "deploy-checklist" }),
        &ws,
        &rules,
    ))
    .to_string();
    assert!(get_dep.contains("VAULT_DEPLOY_BODY"));

    std::env::remove_var("PCTX_VAULT");
    let _ = std::fs::remove_dir_all(&base);
}
