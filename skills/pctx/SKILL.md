---
name: pctx
description: Refine user prompts, redact secrets, and load workspace context on demand via the pctx MCP server to minimize token usage.
---

# pctx — Context & Token Optimizer

When this skill is active:
1. Call `pctx_prepare(prompt, workspace)` once with the user's prompt and current workspace path.
2. Work strictly from the returned `refined_prompt`, `facts`, and symbol `index` (do **not** read entire files upfront).
3. Whenever you need implementation details for a specific file/symbol, call `pctx_expand(path, start_line, max_lines)`.
4. Before delivering your final answer, if `placeholders` is non-empty, call `pctx_restore(text, placeholders)`.
