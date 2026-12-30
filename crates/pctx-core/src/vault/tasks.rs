use pulldown_cmark::{Event, Options, Parser};

#[derive(Debug, Clone)]
pub struct ParsedTask {
    pub line_num: usize,
    pub task_id: Option<String>,
    pub status: String,
    pub priority: i64,
    pub text: String,
    pub line_hash: String,
}

pub fn parse_tasks(full_raw: &str, body: &str, body_start_line: usize) -> Vec<ParsedTask> {
    let all_lines: Vec<&str> = full_raw.lines().collect();
    let mut tasks = Vec::new();
    let mut seen_lines = std::collections::HashSet::new();

    let parser = Parser::new_ext(body, Options::ENABLE_TASKLISTS).into_offset_iter();
    for (event, range) in parser {
        if let Event::TaskListMarker(checked) = event {
            let rel_line = body[..range.start].bytes().filter(|&b| b == b'\n').count();
            let line_num = body_start_line + rel_line;
            if !seen_lines.insert(line_num) {
                continue;
            }
            let raw_line = all_lines
                .get(line_num.saturating_sub(1))
                .copied()
                .unwrap_or("");
            let text = clean_task_text(raw_line);
            if text.is_empty() {
                continue;
            }
            let task_id = extract_task_id(&text);
            let priority = extract_priority(&text);
            let status = if checked { "done" } else { "open" }.to_string();
            let line_hash = blake3::hash(raw_line.as_bytes()).to_hex().to_string();

            tasks.push(ParsedTask {
                line_num,
                task_id,
                status,
                priority,
                text,
                line_hash,
            });
        }
    }

    tasks
}

fn clean_task_text(raw_line: &str) -> String {
    let t = raw_line.trim();
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    t.to_string()
}

pub fn extract_task_id(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    let trimmed = first.trim_end_matches(':');
    if let Some(num) = trimmed.strip_prefix("T-") {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn extract_priority(text: &str) -> i64 {
    for tok in text.split_whitespace() {
        if let Some(rest) = tok.strip_prefix("#prio") {
            if let Ok(p) = rest.parse::<i64>() {
                return p.clamp(1, 5);
            }
        }
    }
    3
}
