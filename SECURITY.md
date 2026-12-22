# Security Policy

## Supported Versions

Only the latest release on the `main` branch receives security fixes and hook-contract updates.

| Version | Supported |
| :--- | :---: |
| `v3.x` (`main`) | ✅ |
| `v2.x` | ⚠️ Security fixes backported on best-effort basis |
| `< v2.0` | ❌ |

---

## Threat Model Scope

`pctx` runs locally with access to the user's workspace, `~/PctxVault`, and Antigravity hook payloads (`stdin` JSON). Areas of particular security relevance:

1. **Path traversal & scope isolation:** preventing cross-project/cross-role leakage in `~/PctxVault` or arbitrary file access outside the configured workspace.
2. **Hook injection & JSON safety:** safe parsing of `PreToolUse` / `PostToolUse` / `Stop` payloads without executing untrusted command strings or leaking secrets in `reason` messages.
3. **Atomic file updates (`CAS`):** safe temporary-file + rename writes in `tasks.md`, `handoff.md`, `mcp_config.json`, and `hooks.json` so concurrent edits do not corrupt configuration.
4. **Secret handling:** `pctx` must never log, index, commit, or transmit API keys, tokens, `.env` files, or private conversation transcripts.

---

## Reporting a Vulnerability

**Please do NOT open a public GitHub issue for security vulnerabilities.**

To report a vulnerability privately:

1. Open a **GitHub Security Advisory** (`Security` tab → `Report a vulnerability`) in this repository (`felipeamlozano-ui/pctx`).
2. Include:
   - Affected version / commit hash
   - Component (`hook`, `mcp`, `vault`, `installer`, or `cli`)
   - Minimal reproduction steps or sanitized payload (remove any real secrets/tokens/paths)
   - Potential impact and suggested fix (if known)

### Response Targets
- **Initial acknowledgment:** within 72 hours
- **Triage & severity assessment:** within 7 days
- **Fix / advisory publication:** coordinated privately before public disclosure

Thank you for helping keep `pctx` and its users safe.
