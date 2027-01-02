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
    assert_eq!(skill.references.len(), 4);
    for ref_name in [
        "foundations",
        "archetypes",
        "motion-and-scroll",
        "checklists",
    ] {
        let r = find_builtin_reference("ui-design", ref_name).expect("ref");
        assert!(!r.content.is_empty());
    }
}
