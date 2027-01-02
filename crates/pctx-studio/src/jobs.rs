//! Asynchronous job queue for **pctx Studio** daemon endpoints.
//!
//! All heavy media operations return `202 Accepted` immediately with a `job_id`
//! and emit real-time progress events over the existing `/ws/telemetry` broadcast channel.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::{pipeline, worker, StudioError, StudioResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StudioJobKind {
    Cutout,
    Depth,
    Upscale,
    SliceVideo,
    Optimize,
    Setup,
}

impl StudioJobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cutout => "cutout",
            Self::Depth => "depth",
            Self::Upscale => "upscale",
            Self::SliceVideo => "slice-video",
            Self::Optimize => "optimize",
            Self::Setup => "setup",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StudioJobStatus {
    Queued,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioJobRecord {
    pub job_id: String,
    pub kind: StudioJobKind,
    pub status: StudioJobStatus,
    pub pct: u8,
    pub stage: String,
    pub outputs: Vec<String>,
    pub error: Option<String>,
    pub created_ms: u128,
    pub updated_ms: u128,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StudioJobRequest {
    pub kind: StudioJobKind,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub out_dir: Option<String>,
    #[serde(default)]
    pub padding_pct: Option<f32>,
    #[serde(default)]
    pub scale: Option<u32>,
    #[serde(default)]
    pub frames: Option<usize>,
    #[serde(default)]
    pub quality: Option<u8>,
    #[serde(default)]
    pub tier: Option<String>,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct StudioJobQueue {
    jobs: Arc<Mutex<HashMap<String, StudioJobRecord>>>,
    seq: Arc<Mutex<u64>>,
    tx: broadcast::Sender<Value>,
}

impl StudioJobQueue {
    pub fn new(tx: broadcast::Sender<Value>) -> Self {
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            seq: Arc::new(Mutex::new(0)),
            tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }

    pub fn list(&self) -> Vec<StudioJobRecord> {
        let mut out: Vec<StudioJobRecord> = self
            .jobs
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_ms));
        out
    }

    pub fn get(&self, job_id: &str) -> Option<StudioJobRecord> {
        self.jobs.lock().ok()?.get(job_id).cloned()
    }

    fn emit_update(&self, rec: &StudioJobRecord) {
        let event = json!({
            "type": "studio_job",
            "job_id": rec.job_id,
            "kind": rec.kind.as_str(),
            "status": rec.status,
            "pct": rec.pct,
            "stage": rec.stage,
            "outputs": rec.outputs,
            "error": rec.error,
        });
        let _ = self.tx.send(event);
    }

    fn update_job<F>(&self, job_id: &str, f: F)
    where
        F: FnOnce(&mut StudioJobRecord),
    {
        if let Ok(mut map) = self.jobs.lock() {
            if let Some(rec) = map.get_mut(job_id) {
                f(rec);
                rec.updated_ms = now_ms();
                self.emit_update(rec);
            }
        }
    }

    pub fn enqueue(&self, req: StudioJobRequest) -> StudioResult<StudioJobRecord> {
        let id = {
            let mut s = self
                .seq
                .lock()
                .map_err(|_| StudioError::Validation("job sequence lock poisoned".into()))?;
            *s += 1;
            format!("studio-{}-{}", now_ms(), *s)
        };

        let ts = now_ms();
        let record = StudioJobRecord {
            job_id: id.clone(),
            kind: req.kind,
            status: StudioJobStatus::Queued,
            pct: 0,
            stage: "queued".to_string(),
            outputs: Vec::new(),
            error: None,
            created_ms: ts,
            updated_ms: ts,
        };

        if let Ok(mut map) = self.jobs.lock() {
            map.insert(id.clone(), record.clone());
        }
        self.emit_update(&record);

        let queue = self.clone();
        let job_id = id.clone();
        tokio::task::spawn_blocking(move || {
            queue.update_job(&job_id, |r| {
                r.status = StudioJobStatus::Running;
                r.stage = "starting".to_string();
            });

            let result = execute_job(&req, |pct, stage| {
                queue.update_job(&job_id, |r| {
                    r.pct = pct;
                    r.stage = stage.to_string();
                });
            });

            match result {
                Ok(outputs) => {
                    queue.update_job(&job_id, |r| {
                        r.status = StudioJobStatus::Done;
                        r.pct = 100;
                        r.stage = "done".to_string();
                        r.outputs = outputs;
                    });
                }
                Err(err) => {
                    queue.update_job(&job_id, |r| {
                        r.status = StudioJobStatus::Failed;
                        r.stage = "failed".to_string();
                        r.error = Some(err.to_string());
                    });
                }
            }
        });

        Ok(record)
    }
}

fn require_field(val: &Option<String>, name: &str) -> StudioResult<PathBuf> {
    val.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| StudioError::Validation(format!("missing required field '{name}'")))
}

fn execute_job<F>(req: &StudioJobRequest, on_progress: F) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    match req.kind {
        StudioJobKind::Cutout => {
            let input = require_field(&req.input, "input")?;
            let output = require_field(&req.output, "output")?;
            let padding = req.padding_pct.unwrap_or(10.0);
            pipeline::cutout(&input, &output, padding, on_progress)
        }
        StudioJobKind::Depth => {
            let input = require_field(&req.input, "input")?;
            let output = require_field(&req.output, "output")?;
            pipeline::depth(&input, &output, on_progress)
        }
        StudioJobKind::Upscale => {
            let input = require_field(&req.input, "input")?;
            let output = require_field(&req.output, "output")?;
            pipeline::upscale(&input, &output, req.scale.unwrap_or(2), on_progress)
        }
        StudioJobKind::SliceVideo => {
            let input = require_field(&req.input, "input")?;
            let out_dir = require_field(&req.out_dir, "out_dir")?;
            pipeline::slice_video(
                &input,
                &out_dir,
                req.frames.unwrap_or(90),
                req.quality.unwrap_or(82),
                on_progress,
            )
        }
        StudioJobKind::Optimize => {
            let input = require_field(&req.input, "input")?;
            let out_dir = require_field(&req.out_dir, "out_dir")?;
            pipeline::optimize(&input, &out_dir, on_progress)
        }
        StudioJobKind::Setup => {
            let tier = req.tier.as_deref().unwrap_or("auto");
            worker::setup_studio_venv(tier, on_progress)
        }
    }
}
