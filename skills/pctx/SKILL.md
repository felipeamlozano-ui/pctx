---
name: pctx
description: Autonomous context & token optimizer unified with /token-economy. Refines prompts, redacts secrets, skeletonizes ASTs, monitors N* session health, compiles zero-loss handoffs, and reports savings.
---

# pctx + /token-economy — Autonomous Context & Session Optimizer

Whenever `/pctx` (or `/token-economy`) is invoked on a large/unfamiliar repo or multi-file task (>3 files), execute this lean pipeline:

1. **Detect workspace**: Use the active workspace root (or `.`).
2. **Prepare once per task (before reading full files)**:
   - Call MCP `pctx_prepare(prompt, workspace)` once when starting unfamiliar repo exploration or >3-file tasks (skip for single known files or direct Q&A).
   - Use `refined_prompt` and `index` (`@L<line>`).
3. **Expand slices on demand**:
   - Call `pctx_expand(path, start_line, max_lines, workspace)` or `read_file(StartLine, EndLine)` in parallel.
4. **Monitor session health only on long sessions**:
   - Call `pctx_session_tick` / `pctx_handoff` only on `/compact` or after >15 user turns.
5. **Swarm CodeGraph & Shared Blackboard (`/swarm`)**:
   - Coordinator calls `pctx_graph_query(workspace, seeds)` once to partition disjoint subgraphs among workers.
   - Workers call `pctx_mem_sync(workspace, since_seq)` to read shared findings, claim files via `pctx_mem_put(..., namespace="claims")`, and persist findings via `pctx_mem_put` instead of passing raw file contents.
6. **Restore secrets only if needed**:
   - Call `pctx_restore` **only** when `placeholders` is non-empty.
7. **Report telemetry concisely** when `/pctx` was explicitly invoked:
   - `pctx: saved <pct>% | KV-hit <ratio>`.
