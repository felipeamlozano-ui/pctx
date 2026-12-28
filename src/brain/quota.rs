use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;

use crate::types::{PctxError, Result};

#[derive(Debug, Clone, Serialize)]
pub struct SessionQuota {
    pub id: String,
    pub short_id: String,
    pub api_calls: usize,
    pub first_input_tokens: u64,
    pub peak_ctx_tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub cache_hit_pct: f64,
    pub top_model: String,
    pub errors: usize,
    pub hook_denies: usize,
    pub bottlenecks: Vec<String>,
}

fn default_brain_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join(".gemini")
            .join("antigravity")
            .join("brain")
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".gemini")
            .join("antigravity")
            .join("brain")
    } else {
        PathBuf::from(".gemini").join("antigravity").join("brain")
    }
}

fn find_transcript_file(session_dir: &Path) -> Option<PathBuf> {
    let logs = session_dir.join(".system_generated").join("logs");
    let full = logs.join("transcript_full.jsonl");
    if full.is_file() {
        return Some(full);
    }
    let compact = logs.join("transcript.jsonl");
    if compact.is_file() {
        return Some(compact);
    }
    None
}

fn get_u64(v: &Value, keys: &[&str]) -> u64 {
    for k in keys {
        if let Some(n) = v.get(*k).and_then(|x| x.as_u64()) {
            return n;
        }
    }
    0
}

fn parse_session_transcript(id: &str, path: &Path) -> SessionQuota {
    let short_id = id.chars().take(8).collect::<String>();
    let mut api_calls = 0usize;
    let mut first_input_tokens = 0u64;
    let mut peak_ctx_tokens = 0u64;
    let mut input_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut model_counts: HashMap<String, usize> = HashMap::new();
    let mut errors = 0usize;
    let mut hook_denies = 0usize;

    let Ok(file) = File::open(path) else {
        return SessionQuota {
            id: id.to_string(),
            short_id,
            api_calls: 0,
            first_input_tokens: 0,
            peak_ctx_tokens: 0,
            input_tokens: 0,
            cache_read_tokens: 0,
            output_tokens: 0,
            cache_hit_pct: 0.0,
            top_model: "-".to_string(),
            errors: 0,
            hook_denies: 0,
            bottlenecks: Vec::new(),
        };
    };

    let reader = BufReader::new(file);
    for line in reader.lines().map_while(|l| l.ok()) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // Model tracking
        let model = v
            .get("model")
            .and_then(|x| x.as_str())
            .or_else(|| {
                v.get("metadata")
                    .and_then(|m| m.get("model"))
                    .and_then(|x| x.as_str())
            });
        if let Some(m) = model {
            if !m.is_empty() {
                *model_counts.entry(m.to_string()).or_insert(0) += 1;
            }
        }

        // Token usage tracking (supports root-level Antigravity transcript fields + nested usage objects)
        let usage = v
            .get("usage")
            .or_else(|| v.get("token_usage"))
            .or_else(|| v.get("metadata").and_then(|m| m.get("usage")))
            .unwrap_or(&v);
        let inp = get_u64(usage, &["input_tokens", "prompt_tokens", "inputTokens"]);
        let cache = get_u64(
            usage,
            &[
                "cache_read_tokens",
                "cached_tokens",
                "cache_read_input_tokens",
                "cacheReadTokens",
            ],
        );
        let out = get_u64(usage, &["output_tokens", "completion_tokens", "outputTokens"]);
        let ctx = inp.saturating_add(cache);
        if inp > 0 || cache > 0 || out > 0 {
            api_calls += 1;
            if first_input_tokens == 0 && ctx > 0 {
                first_input_tokens = ctx;
            }
            if ctx > peak_ctx_tokens {
                peak_ctx_tokens = ctx;
            }
            input_tokens = input_tokens.saturating_add(inp);
            cache_read_tokens = cache_read_tokens.saturating_add(cache);
            output_tokens = output_tokens.saturating_add(out);
        }

        // Error tracking (case-insensitive status matching for real transcripts with "ERROR")
        let err_text = v.get("error").and_then(|e| match e {
            Value::Null => None,
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            Value::Object(map) if map.is_empty() => None,
            Value::Array(arr) if arr.is_empty() => None,
            other => Some(other.to_string()),
        });
        let is_err_status = v
            .get("status")
            .and_then(|s| s.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("error"));
        let has_err = err_text.is_some() || is_err_status;
        if has_err {
            errors += 1;
        }

        // Hook deny tracking: inspect error field (string or JSON object/array)
        // and content on ERROR entries, so reading source code/logs never inflates counts.
        let contains_deny_phrase = |s: &str| {
            let low = s.to_ascii_lowercase();
            low.contains("denied by pre-tool hook") || low.contains("hook_deny")
        };
        let is_hook_deny = err_text.as_deref().is_some_and(contains_deny_phrase)
            || (is_err_status
                && v.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(contains_deny_phrase));
        if is_hook_deny {
            hook_denies += 1;
        }
    }

    let total_in = input_tokens.saturating_add(cache_read_tokens);
    let cache_hit_pct = if total_in > 0 {
        ((cache_read_tokens as f64 / total_in as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };

    let top_model = model_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(m, _)| m)
        .unwrap_or_else(|| "-".to_string());

    let mut bottlenecks = Vec::new();
    if peak_ctx_tokens >= 180_000 {
        bottlenecks.push("high_ctx".to_string());
    }
    if total_in > 0 && cache_hit_pct < 50.0 {
        bottlenecks.push("low_cache".to_string());
    }
    if errors >= 5 {
        bottlenecks.push("high_errors".to_string());
    }
    if hook_denies >= 3 {
        bottlenecks.push("hook_churn".to_string());
    }

    SessionQuota {
        id: id.to_string(),
        short_id,
        api_calls,
        first_input_tokens,
        peak_ctx_tokens,
        input_tokens,
        cache_read_tokens,
        output_tokens,
        cache_hit_pct,
        top_model,
        errors,
        hook_denies,
        bottlenecks,
    }
}

pub fn run_quota_audit(last: usize, json: bool) -> Result<()> {
    let brain_dir = default_brain_dir();
    if !brain_dir.is_dir() {
        return Err(PctxError::Config(format!(
            "brain directory not found: {}",
            brain_dir.display()
        )));
    }

    let mut entries: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(&brain_dir)?.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(transcript) = find_transcript_file(&dir) else {
            continue;
        };
        let mtime = fs::metadata(&transcript)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let id = entry.file_name().to_string_lossy().to_string();
        entries.push((mtime, id, transcript));
    }

    entries.sort_by(|a, b| b.0.cmp(&a.0));
    entries.truncate(last.max(1));

    let sessions: Vec<SessionQuota> = entries
        .into_iter()
        .map(|(_, id, path)| parse_session_transcript(&id, &path))
        .collect();

    if json {
        let out = serde_json::to_string_pretty(&sessions)?;
        println!("{out}");
    } else {
        println!(
            "{:<10} {:>5} {:>9} {:>9} {:>7} {:>5} {:>6} {:<20} {}",
            "SESSION", "CALLS", "PEAK_CTX", "OUT_TOK", "CACHE%", "ERRS", "DENY", "MODEL", "FLAGS"
        );
        for s in &sessions {
            let flags = if s.bottlenecks.is_empty() {
                "-".to_string()
            } else {
                s.bottlenecks.join(",")
            };
            println!(
                "{:<10} {:>5} {:>9} {:>9} {:>6.1}% {:>5} {:>6} {:<20} {}",
                s.short_id,
                s.api_calls,
                s.peak_ctx_tokens,
                s.output_tokens,
                s.cache_hit_pct,
                s.errors,
                s.hook_denies,
                s.top_model.chars().take(20).collect::<String>(),
                flags
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_root_level_tokens_and_uppercase_error_status() {
        let dir = std::env::temp_dir().join(format!("pctx_quota_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("transcript_full.jsonl");
        let lines = [
            r#"{"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-helium-low","input_tokens":1000,"cache_read_tokens":9000,"output_tokens":200}"#,
            r#"{"type":"PLANNER_RESPONSE","status":"ERROR","model":"gemini-helium-low","input_tokens":500,"cache_read_tokens":19500,"output_tokens":100,"error":"timeout"}"#,
            r#"{"type":"GENERIC","status":"ERROR","content":"tool call denied by pre-tool hook: Blocked"}"#,
            r#"{"type":"GENERIC","status":"DONE","content":"source code mentioning denied by pre-tool hook and hook_deny"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":{"code":"HOOK_DENY","msg":"blocked"}}"#,
            r#"{"type":"GENERIC","status":"ERROR","error":"tool_error","content":"denied by pre-tool hook: oversized"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":"","content":"empty error ignored"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":{},"content":"empty error object ignored"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":null,"content":"null error ignored"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":"   ","content":"whitespace error ignored"}"#,
            r#"{"type":"GENERIC","status":"DONE","error":[],"content":"empty error array ignored"}"#,
        ];
        fs::write(&file, lines.join("\n")).unwrap();

        let q = parse_session_transcript("test-session-1234", &file);
        assert_eq!(q.api_calls, 2);
        assert_eq!(q.first_input_tokens, 10_000);
        assert_eq!(q.peak_ctx_tokens, 20_000);
        assert_eq!(q.input_tokens, 1_500);
        assert_eq!(q.cache_read_tokens, 28_500);
        assert_eq!(q.output_tokens, 300);
        assert_eq!(q.errors, 4);
        assert_eq!(q.hook_denies, 3);
        assert_eq!(q.top_model, "gemini-helium-low");
        assert!((q.cache_hit_pct - 95.0).abs() < 0.01);

        let _ = fs::remove_dir_all(&dir);
    }
}
