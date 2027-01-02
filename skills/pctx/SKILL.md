---
name: pctx
description: Autonomous context, token, swarm & policy optimizer for pctx v4. Uses 8 polymorphic MCP tools, 4 policy presets, AST skeletons, Mini-LSP code graph, entropy log folding, and zero-loss handoffs.
---

# pctx v4 — Autonomous Context & Session Optimizer

Whenever `/pctx` (or `/token-economy`) is invoked on a large/unfamiliar repo or multi-file task (>3 files), use the **8 polymorphic v4 MCP tools** (`pctx serve-mcp --profile v4`) instead of reading full files or pasting raw logs.

## 8 Polymorphic v4 MCP Tools

| Tool | Actions (`action`) | Key Arguments | Purpose |
| :--- | :--- | :--- | :--- |
| `pctx_code` | `recall`, `skeleton`, `expand`, `callers`, `callees`, `impact`, `tests` | `workspace`, `query`, `target`, `path`, `start_line`, `max_lines` | Cross-session recall, AST symbol skeletons, bounded slice expansion, and Mini-LSP call-graph queries. |
| `pctx_swarm` | `plan`, `slice`, `publish`, `sync`, `merge`, `status` | `workspace`, `key`, `value`, `since_seq`, `namespace` | Swarm partitioning and shared blackboard coordination without duplicating file contents. |
| `pctx_browser` | `inspect`, `run_playbook`, `run_recipe`, `save_recipe` | `workspace`, `url`, `recipe`, `max_tokens` | Token-pruned AX/DOM inspection and reusable multi-step browser playbooks/recipes. |
| `pctx_vault` | `board`, `task_update`, `brief`, `checkpoint`, `remember` | `workspace`, `role`, `task_id`, `done`, `summary` | Obsidian Vault board/tasks, role briefs, checkpoints, and episodic memory writes. |
| `pctx_skill` | `match`, `get` | `workspace`, `prompt`, `id`, `full` | Route prompts to top-k matching vault skills (`full=true` loads full Markdown body). |
| `pctx_handoff` | `health`, `compile` | `workspace`, `next_step`, `max_tokens`, `t_used` | Session `N*` health check and zero-loss handoff compilation (use on `/compact` or >15 turns). |
| `pctx_log` | `fold`, `diff_summary` | `text`, `passed` | Entropy-based log folding and concise diff summaries. |
| `pctx_policy` | `status`, `explain` | `workspace` | Inspect active policy preset, guard flags, budgets, and effective ACL overrides. |

## Policy Presets

Configured globally or per-workspace (`.pctx/policy.toml`):

| Preset | Guards (`read`/`cmd`/`browser`/`ast_outline_first`/`log_fold_auto`) | Isolation & ACL |
| :--- | :--- | :--- |
| `observe` | All off (telemetry/visibility only). | `block_secrets=false`, `isolate_skills=false`, `deentity_reversible=false`, `enforce_light_subagents=false`. |
| `balanced` | Only `log_fold_auto=true`. | `block_secrets=true`, default denied paths. |
| `economy` *(default)* | All 5 guards enabled. | `block_secrets=true`, `isolate_skills=true`, `enforce_light_subagents=true`, default denied paths. |
| `fortress` | All 5 guards enabled. | Same as `economy` plus `deentity_reversible=true` and extra denied paths (`secrets/**`, `.ssh/**`). |

## Recommended Workflow

1. **Locate before reading**: Call `pctx_code(action="recall" | "skeleton", ...)` or `pctx_code(action="callers" | "callees" | "impact" | "tests", ...)` first.
2. **Expand bounded slices**: Call `pctx_code(action="expand", path, start_line, max_lines, workspace)` in parallel.
3. **Fold verbose outputs**: Pass long test/build logs or diffs through `pctx_log(action="fold" | "diff_summary", text=...)`.
4. **Coordinate swarms**: Partition work with `pctx_swarm(action="plan" | "slice")` and sync findings via `publish`/`sync`/`merge`/`status`.
5. **Batch browser work**: Prefer `pctx_browser(action="run_playbook" | "run_recipe")` over repeated manual browser steps.
6. **Maintain session health**: Run `pctx_handoff(action="health")` / `compile` on `/compact` or long sessions, and check active guardrails with `pctx_policy(action="status" | "explain")`.

## CLI Commands

- `pctx probe [--json]` — Hardware/runtime capability probe (`pctx_sidecar`).
- `pctx graph callers|callees|impact|tests <target>` — Query the persistent Mini-LSP code graph.
- `pctx skeleton <file>` — Emit a compact AST skeleton for a workspace file.
- `pctx policy status|explain|set-preset <observe|balanced|economy|fortress>` — Manage workspace policy presets.
- `pctx daemon [--port 4200]` — Start the local v4 control-panel daemon (session token stored at `~/.pctx/daemon.token`, `%USERPROFILE%\.pctx\daemon.token` on Windows).
- `pctx browser prune <json_file> [--max-tokens N] [--url URL] [--title TITLE]` — Prune an exported AX/DOM JSON snapshot to a token budget.
- `pctx sidecar` — Companion sidecar crate (`crates/pctx-sidecar`) used by `pctx probe` and runtime helpers.

## On-Demand Skills (Lazy-Loaded)

- `ui-design` — Activate only for UI, visual design, front-end, landing pages, dashboards, mobile apps, design systems, or animations.
- Load: `pctx skill get ui-design` (or `pctx_skill(action="get", id="ui-design")`); selective refs via `--ref foundations|archetypes|motion-and-scroll|cinematic-3d|checklists`.

