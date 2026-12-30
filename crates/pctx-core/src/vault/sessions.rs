use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::types::{PctxError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    Ready,
    InProgress,
    Done,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DagTask {
    pub id: String,
    pub role: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub status: TaskStatus,
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrchestratorFrontmatter {
    pub session_id: String,
    pub project: String,
    pub tasks: Vec<DagTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionFact {
    pub seq: u64,
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub author: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerResult {
    pub task_id: String,
    pub role: String,
    pub owner: String,
    pub assigned_slice: String,
    pub summary: String,
    #[serde(default)]
    pub facts: Vec<SessionFact>,
}

#[derive(Debug, Clone)]
pub struct SessionLayout {
    pub session_dir: PathBuf,
    pub orchestrator_path: PathBuf,
    pub shared_facts_path: PathBuf,
    pub workers_dir: PathBuf,
}

impl SessionLayout {
    pub fn from_dir(session_dir: PathBuf) -> Self {
        let orchestrator_path = session_dir.join("orchestrator.md");
        let shared_facts_path = session_dir.join("shared_facts.md");
        let workers_dir = session_dir.join("workers");
        Self {
            session_dir,
            orchestrator_path,
            shared_facts_path,
            workers_dir,
        }
    }
}

/// Resolves the session directory under `01_projects/<slug>/sessions/<session_id>/`
/// when an Obsidian vault directory is configured and exists, or falls back to
/// `<workspace>/.pctx/sessions/<session_id>/`.
pub fn resolve_session_dir(
    vault_dir: Option<&Path>,
    project_slug: &str,
    workspace: &Path,
    session_id: &str,
) -> PathBuf {
    let safe_slug = slugify(project_slug);
    let safe_session = slugify(session_id);
    if let Some(vault) = vault_dir {
        if vault.exists() {
            return vault
                .join("01_projects")
                .join(safe_slug)
                .join("sessions")
                .join(safe_session);
        }
    }
    workspace.join(".pctx").join("sessions").join(safe_session)
}

/// Initializes a sharded multi-agent session directory with `orchestrator.md`,
/// `shared_facts.md`, and `workers/`.
pub fn init_session(
    vault_dir: Option<&Path>,
    project_slug: &str,
    workspace: &Path,
    session_id: &str,
    tasks: Vec<DagTask>,
) -> Result<SessionLayout> {
    let session_dir = resolve_session_dir(vault_dir, project_slug, workspace, session_id);
    let layout = SessionLayout::from_dir(session_dir);
    fs::create_dir_all(&layout.workers_dir)?;

    let fm = OrchestratorFrontmatter {
        session_id: session_id.to_string(),
        project: slugify(project_slug),
        tasks,
    };
    let orch_body = format!(
        "# Session `{}`\n\nMulti-agent DAG coordinator for project `{}`.\n",
        fm.session_id, fm.project
    );
    write_orchestrator(&layout.orchestrator_path, &fm, &orch_body)?;

    if !layout.shared_facts_path.exists() {
        let facts_init = format!(
            "---\nsession_id: {}\nproject: {}\n---\n\n# Shared Facts\n\nHuman-readable mirror of `memory.redb` facts.\n",
            fm.session_id, fm.project
        );
        write_atomic(&layout.shared_facts_path, &facts_init)?;
    }

    Ok(layout)
}

/// Reads and parses `orchestrator.md` YAML frontmatter and body.
pub fn read_orchestrator(session_dir: &Path) -> Result<(OrchestratorFrontmatter, String)> {
    let path = session_dir.join("orchestrator.md");
    let raw = fs::read_to_string(&path)?;
    let (yaml, body) = split_yaml_frontmatter(&raw).ok_or_else(|| {
        PctxError::Config(format!(
            "orchestrator.md missing YAML frontmatter: {}",
            path.display()
        ))
    })?;
    let fm: OrchestratorFrontmatter = serde_yaml::from_str(yaml)
        .map_err(|e| PctxError::Config(format!("invalid orchestrator frontmatter YAML: {e}")))?;
    Ok((fm, body.to_string()))
}

/// Atomically writes `workers/<task_id>_<role>.md`, marks the task `done` in
/// `orchestrator.md` (unblocking dependents whose prerequisites are all `done` to
/// `ready`), and appends any delivered facts to `shared_facts.md`.
pub fn publish_worker_result(
    session_dir: &Path,
    result: &WorkerResult,
) -> Result<OrchestratorFrontmatter> {
    let layout = SessionLayout::from_dir(session_dir.to_path_buf());
    fs::create_dir_all(&layout.workers_dir)?;

    // 1. Write worker delivery report atomically.
    let worker_file = layout
        .workers_dir
        .join(format!("{}_{}.md", slugify(&result.task_id), slugify(&result.role)));
    let worker_doc = format!(
        "---\ntask_id: {}\nrole: {}\nowner: {}\nstatus: done\n---\n\n## Assigned Slice\n\n{}\n\n## Delivery Summary\n\n{}\n",
        result.task_id, result.role, result.owner, result.assigned_slice, result.summary
    );
    write_atomic(&worker_file, &worker_doc)?;

    // 2. Update orchestrator DAG atomically: mark done and unblock ready dependents.
    let (mut fm, body) = read_orchestrator(session_dir)?;
    let mut found = false;
    for task in &mut fm.tasks {
        if task.id == result.task_id {
            task.status = TaskStatus::Done;
            task.owner = Some(result.owner.clone());
            found = true;
            break;
        }
    }
    if !found {
        return Err(PctxError::Config(format!(
            "task `{}` not found in orchestrator.md",
            result.task_id
        )));
    }

    let done_ids: BTreeSet<String> = fm
        .tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Done)
        .map(|t| t.id.clone())
        .collect();

    for task in &mut fm.tasks {
        if matches!(task.status, TaskStatus::Pending | TaskStatus::Blocked)
            && task.depends_on.iter().all(|dep| done_ids.contains(dep))
        {
            task.status = TaskStatus::Ready;
        }
    }
    write_orchestrator(&layout.orchestrator_path, &fm, &body)?;

    // 3. Mirror new facts to shared_facts.md atomically.
    if !result.facts.is_empty() {
        let mut current = if layout.shared_facts_path.exists() {
            fs::read_to_string(&layout.shared_facts_path)?
        } else {
            format!(
                "---\nsession_id: {}\nproject: {}\n---\n\n# Shared Facts\n",
                fm.session_id, fm.project
            )
        };
        if !current.ends_with('\n') {
            current.push('\n');
        }
        for fact in &result.facts {
            current.push_str(&format!(
                "- `[seq {}]` **{} / {}** (by `{}`): {}\n",
                fact.seq, fact.namespace, fact.key, fact.author, fact.value
            ));
        }
        write_atomic(&layout.shared_facts_path, &current)?;
    }

    Ok(fm)
}

fn write_orchestrator(path: &Path, fm: &OrchestratorFrontmatter, body: &str) -> Result<()> {
    let yaml = serde_yaml::to_string(fm)
        .map_err(|e| PctxError::Config(format!("failed to serialize orchestrator YAML: {e}")))?;
    let trimmed_body = body.trim_start_matches('\n');
    let content = format!("---\n{yaml}---\n\n{trimmed_body}");
    write_atomic(path, &content)
}

fn split_yaml_frontmatter(raw: &str) -> Option<(&str, &str)> {
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let rest = clean
        .strip_prefix("---\r\n")
        .or_else(|| clean.strip_prefix("---\n"))?;
    let idx = rest.find("\n---")?;
    let yaml = &rest[..idx];
    let after = &rest[idx + 4..];
    let body = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);
    Some((yaml, body))
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}.{nanos}", std::process::id()));
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn slugify(raw: &str) -> String {
    let out: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("pctx_vsess_{label}_{}_{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fallback_to_workspace_dot_pctx_and_dag_unblock_transitions() {
        let ws = temp_dir("fallback");
        let tasks = vec![
            DagTask {
                id: "t1".into(),
                role: "backend".into(),
                depends_on: vec![],
                status: TaskStatus::Ready,
                owner: None,
            },
            DagTask {
                id: "t2".into(),
                role: "tests".into(),
                depends_on: vec!["t1".into()],
                status: TaskStatus::Pending,
                owner: None,
            },
            DagTask {
                id: "t3".into(),
                role: "docs".into(),
                depends_on: vec!["t1".into(), "t2".into()],
                status: TaskStatus::Pending,
                owner: None,
            },
        ];

        let layout = init_session(None, "My Project", &ws, "sess-01", tasks).unwrap();
        assert_eq!(layout.session_dir, ws.join(".pctx/sessions/sess-01"));
        assert!(layout.orchestrator_path.exists());
        assert!(layout.shared_facts_path.exists());
        assert!(layout.workers_dir.is_dir());

        // Publish t1 -> t1 done, t2 unblocked to ready, t3 still pending.
        let fm1 = publish_worker_result(
            &layout.session_dir,
            &WorkerResult {
                task_id: "t1".into(),
                role: "backend".into(),
                owner: "worker-a".into(),
                assigned_slice: "src/service.rs".into(),
                summary: "Implemented service endpoint.".into(),
                facts: vec![SessionFact {
                    seq: 1,
                    namespace: "contracts".into(),
                    key: "api_v1".into(),
                    value: "POST /items returns 201".into(),
                    author: "worker-a".into(),
                }],
            },
        )
        .unwrap();

        assert_eq!(fm1.tasks[0].status, TaskStatus::Done);
        assert_eq!(fm1.tasks[0].owner.as_deref(), Some("worker-a"));
        assert_eq!(fm1.tasks[1].status, TaskStatus::Ready);
        assert_eq!(fm1.tasks[2].status, TaskStatus::Pending);
        assert!(layout.workers_dir.join("t1_backend.md").exists());

        let facts_md = fs::read_to_string(&layout.shared_facts_path).unwrap();
        assert!(facts_md.contains("POST /items returns 201"));

        // Publish t2 -> t2 done, t3 unblocked to ready.
        let fm2 = publish_worker_result(
            &layout.session_dir,
            &WorkerResult {
                task_id: "t2".into(),
                role: "tests".into(),
                owner: "worker-b".into(),
                assigned_slice: "tests/service_test.rs".into(),
                summary: "Added integration tests.".into(),
                facts: vec![],
            },
        )
        .unwrap();

        assert_eq!(fm2.tasks[1].status, TaskStatus::Done);
        assert_eq!(fm2.tasks[2].status, TaskStatus::Ready);
        assert!(layout.workers_dir.join("t2_tests.md").exists());

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn uses_vault_projects_path_when_vault_exists() {
        let vault = temp_dir("vault");
        let ws = temp_dir("ws");

        let layout = init_session(Some(&vault), "pctx", &ws, "s-42", vec![]).unwrap();
        assert_eq!(
            layout.session_dir,
            vault.join("01_projects/pctx/sessions/s-42")
        );

        let _ = fs::remove_dir_all(&vault);
        let _ = fs::remove_dir_all(&ws);
    }
}
