---
name: pctx
description: Autonomous context & token optimizer. When /pctx is invoked, automatically refines prompts, redacts secrets, indexes symbols, expands slices on demand, restores placeholders, and reports savings.
---

# pctx — Autonomous Context & Token Optimizer

Whenever `/pctx` is invoked on any project, execute this pipeline **automatically** without asking the user for paths or extra steps:

1. **Detect workspace**: Use the active workspace root (or current working directory `.`).
2. **Prepare immediately (before reading any project files)**:
   - Prefer MCP tool `pctx_prepare(prompt, workspace)`.
   - If the `pctx` MCP server is not loaded in the current session, immediately run via shell:
     `pctx --workspace "<workspace>" prepare "<prompt>"`
3. **Navigate strictly via the symbol index**:
   - Use `refined_prompt`, `facts`, and `index` (`@L<line>`) returned by `pctx_prepare`.
   - Do **not** read entire files upfront with `read_file` or `cat`.
4. **Expand slices on demand**:
   - Whenever you need implementation details for a symbol or file, call `pctx_expand(path, start_line, max_lines, workspace)` (or `pctx --workspace "<workspace>" expand <path> --start <line> --lines <n>`).
5. **Restore secrets before answering**:
   - If `placeholders` from step 2 is non-empty, call `pctx_restore(text, placeholders, workspace)` before delivering the final answer.
6. **Report telemetry concisely**:
   - End with a single compact line showing the real savings from `pctx_prepare` (or `pctx_stats(workspace)`), e.g. `pctx: saved 99.96% (5.9 KB / 16.6 MB) in 98 ms`.
