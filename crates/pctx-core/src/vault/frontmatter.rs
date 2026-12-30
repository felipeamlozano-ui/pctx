use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VaultFrontmatter {
    #[serde(rename = "type")]
    pub doc_type: String,
    pub id: Option<String>,
    pub scope: String,
    pub project: Option<String>,
    pub role: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub projects: Vec<String>,
    pub status: Option<String>,
    pub priority: Option<i64>,
    pub updated_at: Option<String>,
    pub origin: Option<String>,
    pub source_path: Option<String>,
    pub assets_dir: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedDoc {
    pub frontmatter: VaultFrontmatter,
    pub frontmatter_json: String,
    pub body: String,
    pub body_start_line: usize,
    pub title: String,
    pub summary: String,
}

pub fn parse_markdown_doc(raw: &str, fallback_id: &str, rel_path: &str) -> ParsedDoc {
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let (fm_opt, body, body_start_line) = split_frontmatter(clean);

    let frontmatter = fm_opt
        .and_then(|yaml| serde_yaml::from_str::<VaultFrontmatter>(yaml).ok())
        .unwrap_or_else(|| infer_frontmatter(fallback_id, rel_path));

    let frontmatter_json = serde_json::to_string(&frontmatter).unwrap_or_else(|_| "{}".into());
    let title = frontmatter
        .name
        .clone()
        .or_else(|| extract_first_heading(body))
        .unwrap_or_else(|| fallback_id.to_string());

    let summary = frontmatter
        .description
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| extract_summary(body));

    ParsedDoc {
        frontmatter,
        frontmatter_json,
        body: body.to_string(),
        body_start_line,
        title,
        summary,
    }
}

fn split_frontmatter(s: &str) -> (Option<&str>, &str, usize) {
    let rest = if let Some(r) = s.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = s.strip_prefix("---\n") {
        r
    } else {
        return (None, s, 1);
    };

    if let Some(idx) = rest.find("\n---") {
        let yaml = &rest[..idx];
        let after = &rest[idx + 4..];
        let body = after
            .strip_prefix("\r\n")
            .or_else(|| after.strip_prefix('\n'))
            .unwrap_or(after);
        let prefix_len = s.len() - body.len();
        let body_start_line = s[..prefix_len].bytes().filter(|&b| b == b'\n').count() + 1;
        return (Some(yaml), body, body_start_line);
    }

    (None, s, 1)
}

fn infer_frontmatter(fallback_id: &str, rel_path: &str) -> VaultFrontmatter {
    let norm = rel_path.replace('\\', "/");
    let (doc_type, scope, project, role) = if let Some(rest) = norm.strip_prefix("01_projects/") {
        let mut parts = rest.split('/');
        let proj = parts.next().unwrap_or("_default").to_string();
        if parts.next() == Some("roles") {
            let r = parts.next().unwrap_or("unknown").to_string();
            (
                "note".to_string(),
                format!("project:{proj}:role:{r}"),
                Some(proj),
                Some(r),
            )
        } else {
            (
                "project".to_string(),
                format!("project:{proj}"),
                Some(proj),
                None,
            )
        }
    } else if let Some(rest) = norm.strip_prefix("01_roles/") {
        let r = rest.split('/').next().unwrap_or("unknown").to_string();
        ("note".to_string(), format!("role:{r}"), None, Some(r))
    } else if norm.starts_with("02_skills/") {
        ("skill".to_string(), "skill".to_string(), None, None)
    } else {
        ("global".to_string(), "global".to_string(), None, None)
    };

    VaultFrontmatter {
        doc_type,
        id: Some(fallback_id.to_string()),
        scope,
        project,
        role,
        name: None,
        description: None,
        triggers: Vec::new(),
        tags: Vec::new(),
        projects: Vec::new(),
        status: Some("active".to_string()),
        priority: Some(3),
        updated_at: None,
        origin: None,
        source_path: None,
        assets_dir: None,
    }
}

fn extract_first_heading(body: &str) -> Option<String> {
    for line in body.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("# ") {
            return Some(h.trim().to_string());
        }
        if let Some(h) = t.strip_prefix("## ") {
            return Some(h.trim().to_string());
        }
    }
    None
}

fn extract_summary(body: &str) -> String {
    let mut parts = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with("<!--") {
            continue;
        }
        parts.push(t);
        if parts.len() >= 3 || parts.join(" ").len() >= 220 {
            break;
        }
    }
    let joined = parts.join(" ");
    if joined.chars().count() <= 220 {
        joined
    } else {
        let mut s: String = joined.chars().take(219).collect();
        s.push('…');
        s
    }
}
