---
name: pctx
description: Autonomous context & token optimizer unified with /token-economy. Refines prompts, redacts secrets, skeletonizes ASTs, monitors N* session health, compiles zero-loss handoffs, and reports savings.
---

# pctx + /token-economy — Autonomous Context & Session Optimizer

Whenever `/pctx` (or `/token-economy`) is invoked on any project, execute this pipeline **automatically**:

1. **Detect workspace**: Use the active workspace root (or `.`).
2. **Prepare immediately (before reading full files)**:
   - Call MCP `pctx_prepare(prompt, workspace)` (or `pctx --workspace "<workspace>" prepare "<prompt>"`).
   - Use `refined_prompt`, `facts`, and `index` (`@L<line>`). Never read entire files upfront when a skeleton or line slice suffices.
3. **Expand slices on demand**:
   - Call `pctx_expand(path, start_line, max_lines, workspace)` for targeted implementation lines.
4. **Monitor session health ($H(t)$ & $N^*$)**:
   - Periodically call `pctx_session_tick(workspace, t_used, t_stale, active_files, diagnostics)`.
   - If `recommendation.action == "prepare_handoff"` or `"reset_now"`, call `pctx_handoff(workspace, next_step)` to compile a deterministic zero-loss State Snapshot (~800–1,500 tokens) before starting a fresh session.
5. **Restore secrets before answering**:
   - If `placeholders` is non-empty, call `pctx_restore(text, placeholders, workspace)` before delivering the final answer.
6. **Report telemetry concisely**:
   - End with one compact line: `pctx: saved <pct>% | KV-hit <ratio> | H=<health> N*=<n_star>`.
