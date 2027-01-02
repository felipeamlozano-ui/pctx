//! Python worker IPC bridge and isolated venv management for **pctx Studio**.
//!
//! Communication uses clean JSON over stdin/stdout:
//! - Input (stdin): single JSON command object
//! - Output (stdout): JSONL events `{"event":"progress","pct":...,"stage":...}`
//!   and `{"event":"done","outputs":[...]}` or `{"event":"error","message":...}`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{StudioError, StudioResult};

pub const WORKER_SCRIPT_SRC: &str = include_str!("../worker/studio_worker.py");
pub const WORKER_REQS_BASE: &str = include_str!("../worker/requirements-base.txt");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorkerProbeInfo {
    pub gpu_backend: Option<String>,
    pub gpu_name: Option<String>,
    pub vram_total_mb: Option<u64>,
    pub vram_free_mb: Option<u64>,
    #[serde(default)]
    pub onnx_providers: Vec<String>,
    #[serde(default)]
    pub cached_models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WorkerEvent {
    Progress {
        pct: u8,
        stage: String,
    },
    Done {
        #[serde(default)]
        outputs: Vec<String>,
        #[serde(default)]
        data: Value,
    },
    Error {
        message: String,
    },
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    let var = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let var = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    var.filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn studio_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("PCTX_STUDIO_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    home_dir().join(".pctx").join("studio")
}

pub fn studio_venv_dir() -> PathBuf {
    studio_dir().join("venv")
}

pub fn studio_models_dir() -> PathBuf {
    studio_dir().join("models")
}

pub fn venv_python_path(venv_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        venv_dir.join("Scripts").join("python.exe")
    }
    #[cfg(not(windows))]
    {
        venv_dir.join("bin").join("python")
    }
}

pub fn find_system_python() -> Option<String> {
    for candidate in ["python3", "python"] {
        if let Ok(out) = Command::new(candidate).arg("--version").output() {
            if out.status.success() {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// Materialize the embedded `studio_worker.py` under `~/.pctx/studio/worker/`.
pub fn ensure_worker_script() -> StudioResult<PathBuf> {
    let dir = studio_dir().join("worker");
    fs::create_dir_all(&dir)?;
    let script_path = dir.join("studio_worker.py");
    let reqs_path = dir.join("requirements-base.txt");
    fs::write(&script_path, WORKER_SCRIPT_SRC)?;
    fs::write(&reqs_path, WORKER_REQS_BASE)?;
    Ok(script_path)
}

/// Execute a JSON command against the Python worker and stream progress events.
pub fn run_worker_command<F>(
    python_bin: &Path,
    cmd: Value,
    mut on_progress: F,
) -> StudioResult<(Vec<String>, Value)>
where
    F: FnMut(u8, &str),
{
    let script_path = ensure_worker_script()?;
    let mut child = Command::new(python_bin)
        .arg(&script_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StudioError::WorkerUnavailable(format!("failed to spawn worker: {e}")))?;

    {
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| StudioError::WorkerUnavailable("worker stdin unavailable".into()))?;
        let line = serde_json::to_string(&cmd)?;
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| StudioError::WorkerUnavailable("worker stdout unavailable".into()))?;
    let reader = BufReader::new(stdout);

    let mut final_result: Option<(Vec<String>, Value)> = None;
    let mut worker_err: Option<String> = None;

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<WorkerEvent>(trimmed) else {
            continue;
        };
        match ev {
            WorkerEvent::Progress { pct, stage } => on_progress(pct, &stage),
            WorkerEvent::Done { outputs, data } => {
                final_result = Some((outputs, data));
            }
            WorkerEvent::Error { message } => {
                worker_err = Some(message);
            }
        }
    }

    let status = child.wait()?;
    if let Some(msg) = worker_err {
        return Err(StudioError::WorkerFailed(msg));
    }
    if !status.success() {
        let stderr = child
            .stderr
            .map(|mut s| {
                let mut buf = String::new();
                let _ = std::io::Read::read_to_string(&mut s, &mut buf);
                buf
            })
            .unwrap_or_default();
        return Err(StudioError::WorkerFailed(format!(
            "worker exited with {status}: {}",
            stderr.trim()
        )));
    }

    final_result.ok_or_else(|| StudioError::WorkerFailed("worker exited without done event".into()))
}

pub fn probe_worker_gpu(python_bin: &Path) -> StudioResult<WorkerProbeInfo> {
    let (_, data) = run_worker_command(
        python_bin,
        json!({
            "op": "probe",
            "models_dir": studio_models_dir().display().to_string(),
        }),
        |_, _| {},
    )?;
    let info: WorkerProbeInfo = serde_json::from_value(data)?;
    Ok(info)
}

/// Create `~/.pctx/studio/venv` and install tier-appropriate dependencies.
pub fn setup_studio_venv<F>(tier_hint: &str, mut on_progress: F) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    let sys_py = find_system_python()
        .ok_or_else(|| StudioError::ToolMissing("python3/python not found in PATH".into()))?;
    let venv_dir = studio_venv_dir();
    let models_dir = studio_models_dir();
    fs::create_dir_all(&models_dir)?;

    on_progress(10, "create_venv");
    if !venv_python_path(&venv_dir).is_file() {
        let status = Command::new(&sys_py)
            .args(["-m", "venv", &venv_dir.display().to_string()])
            .status()
            .map_err(|e| StudioError::ToolFailed(format!("venv creation failed: {e}")))?;
        if !status.success() {
            return Err(StudioError::ToolFailed(format!(
                "python -m venv exited with {status}"
            )));
        }
    }

    let _ = ensure_worker_script()?;
    let reqs_path = studio_dir().join("worker").join("requirements-base.txt");
    let venv_py = venv_python_path(&venv_dir);

    on_progress(35, "install_base_deps");
    let status = Command::new(&venv_py)
        .args(["-m", "pip", "install", "-q", "-r"])
        .arg(&reqs_path)
        .status()
        .map_err(|e| StudioError::ToolFailed(format!("pip install failed: {e}")))?;
    if !status.success() {
        return Err(StudioError::ToolFailed(format!(
            "pip install base deps exited with {status}"
        )));
    }

    let normalized = tier_hint.trim().to_ascii_lowercase();
    let install_cuda = normalized == "cuda"
        || (normalized == "auto"
            && pctx_sidecar::probe::probe_system().profile
                == pctx_sidecar::probe::HardwareProfile::DedicatedGpu);

    on_progress(
        70,
        if install_cuda {
            "install_cuda_runtime"
        } else {
            "install_onnx_runtime"
        },
    );
    let extra_pkg = if install_cuda {
        vec!["onnxruntime-gpu"]
    } else {
        vec!["onnxruntime"]
    };
    let mut cmd = Command::new(&venv_py);
    cmd.args(["-m", "pip", "install", "-q"]);
    cmd.args(extra_pkg);
    let _ = cmd.status();

    on_progress(100, "done");
    Ok(vec![
        venv_dir.display().to_string(),
        models_dir.display().to_string(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_events_deserialize_cleanly() {
        let p: WorkerEvent =
            serde_json::from_str(r#"{"event":"progress","pct":45,"stage":"infer_birefnet"}"#)
                .unwrap();
        assert!(matches!(p, WorkerEvent::Progress { pct: 45, .. }));

        let d: WorkerEvent =
            serde_json::from_str(r#"{"event":"done","outputs":["out.png"]}"#).unwrap();
        assert!(matches!(d, WorkerEvent::Done { outputs, .. } if outputs.len() == 1));
    }
}
