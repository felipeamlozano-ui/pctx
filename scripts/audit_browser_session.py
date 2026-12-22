"""Read-only token & reliability auditor for Antigravity browser subagent transcripts."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

BRAIN_DIR = Path.home() / ".gemini" / "antigravity" / "brain"


def audit_transcript(conv_id: str) -> dict:
    log_path = BRAIN_DIR / conv_id / ".system_generated" / "logs" / "transcript_full.jsonl"
    if not log_path.is_file():
        log_path = BRAIN_DIR / conv_id / ".system_generated" / "logs" / "transcript.jsonl"
    if not log_path.is_file():
        raise FileNotFoundError(f"Transcript not found for conversation: {conv_id}")

    models: dict[str, int] = {}
    turns = 0
    in_tok = cache_tok = out_tok = max_ctx = 0
    snaps = evals = waits = clicks = reads = eval_bytes = max_eval_bytes = 0
    wait_timeouts = other_errors = 0

    for line in log_path.read_text(encoding="utf-8").splitlines():
        d = json.loads(line)
        t = d.get("type")
        if t == "PLANNER_RESPONSE":
            turns += 1
            m = d.get("model") or "unknown"
            models[m] = models.get(m, 0) + 1
            it = int(d.get("input_tokens") or 0)
            ct = int(d.get("cache_read_tokens") or 0)
            ot = int(d.get("output_tokens") or 0)
            in_tok += it
            cache_tok += ct
            out_tok += ot
            max_ctx = max(max_ctx, it + ct)
            for tc in d.get("tool_calls") or []:
                name = tc.get("name") or ""
                args = tc.get("args") or {}
                if "take_snapshot" in name:
                    snaps += 1
                elif "evaluate_script" in name:
                    evals += 1
                    fn_sz = len(str(args.get("function") or "").encode("utf-8"))
                    eval_bytes += fn_sz
                    max_eval_bytes = max(max_eval_bytes, fn_sz)
                elif "wait_for" in name:
                    waits += 1
                elif "click" in name:
                    clicks += 1
                elif name == "read_file":
                    reads += 1
        elif d.get("status") == "ERROR":
            err = str(d.get("error") or "")
            if "Timed out after waiting" in err:
                wait_timeouts += 1
            else:
                other_errors += 1

    primary_model = max(models, key=models.get) if models else "unknown"
    pm_low = primary_model.lower()
    if "helium-low" in pm_low or "flash_lite" in pm_low or "flash-lite" in pm_low:
        model_tier = "PASS"
    elif "hydrogen-tiered" in pm_low or "helium-medium" in pm_low or "hydrogen-low" in pm_low:
        model_tier = "WARN"
    else:
        model_tier = "FAIL"
    checks = {
        "model_helium_low": model_tier == "PASS",
        "max_ctx_<=100k": max_ctx <= 100_000,
        "wait_timeouts_<=1": wait_timeouts <= 1,
        "max_eval_<=4kb": max_eval_bytes <= 4_096,
    }
    passed = sum(1 for v in checks.values() if v)
    verdict = "PASS" if passed == len(checks) else ("WARN" if passed >= 2 and model_tier != "FAIL" else "FAIL")
    return {
        "conversation_id": conv_id,
        "verdict": verdict,
        "model": primary_model,
        "turns": turns,
        "input_tokens": in_tok,
        "cache_read_tokens": cache_tok,
        "output_tokens": out_tok,
        "max_ctx_tokens": max_ctx,
        "take_snapshot": snaps,
        "evaluate_script": evals,
        "evaluate_script_bytes": eval_bytes,
        "max_evaluate_script_bytes": max_eval_bytes,
        "wait_for": waits,
        "wait_timeouts": wait_timeouts,
        "other_errors": other_errors,
        "click": clicks,
        "read_file": reads,
        "checks": checks,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Audit token usage of an Antigravity browser session.")
    parser.add_argument("conversation_id", help="Conversation UUID under ~/.gemini/antigravity/brain")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    args = parser.parse_args(argv)

    report = audit_transcript(args.conversation_id)
    if args.json:
        print(json.dumps(report, indent=2))
        return 0 if report["verdict"] == "PASS" else 1

    print(f"Session: {report['conversation_id'][:8]} | Verdict: {report['verdict']}")
    print(f"  Model: {report['model']} | Turns: {report['turns']}")
    print(
        f"  Tokens: in={report['input_tokens']:,} cache={report['cache_read_tokens']:,} "
        f"out={report['output_tokens']:,} | peak_ctx={report['max_ctx_tokens']:,}"
    )
    print(
        f"  Tools: snapshot={report['take_snapshot']} eval={report['evaluate_script']} "
        f"({report['evaluate_script_bytes']:,}B, max={report['max_evaluate_script_bytes']:,}B) "
        f"wait={report['wait_for']} click={report['click']} read={report['read_file']}"
    )
    print(f"  Errors: wait_timeouts={report['wait_timeouts']} other={report['other_errors']}")
    print(f"  Checks: {report['checks']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
