/// Compresses repetitive stack traces and collapses passing build logs into
/// 1-line tombstones (`[BUILD_OK @ turn k]`).
#[derive(Debug, Clone, Default)]
pub struct LogEntropyFolder;

impl LogEntropyFolder {
    pub fn fold_build_log(turn: usize, log: &str, passed: bool) -> String {
        if passed {
            return format!("[BUILD_OK @ turn {turn}]");
        }
        Self::fold_repetitive_lines(log)
    }

    pub fn fold_repetitive_lines(log: &str) -> String {
        let mut out = Vec::new();
        let mut prev: Option<&str> = None;
        let mut repeat_count = 0usize;

        for line in log.lines() {
            let trimmed = line.trim_end();
            if Some(trimmed) == prev {
                repeat_count += 1;
                continue;
            }
            if repeat_count > 0 {
                out.push(format!("[... repeated {repeat_count} times]"));
                repeat_count = 0;
            }
            out.push(trimmed.to_string());
            prev = Some(trimmed);
        }
        if repeat_count > 0 {
            out.push(format!("[... repeated {repeat_count} times]"));
        }
        out.join("\n")
    }
}
