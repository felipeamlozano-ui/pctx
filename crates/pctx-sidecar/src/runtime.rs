//! Unified lazy-loaded sidecar runtime backed by [`IdleGuard`].
//!
//! Coordinates:
//! - Tier 2A: Pure-Rust `Model2Vec` (`safetensors` + `tokenizer.json`)
//! - Tier 2B: Optional `onnx` (`tract-onnx`) hook with graceful fallback
//! - Tier 3: Optional `slm` (`candle-gguf`) hook with deterministic fallback
//!
//! All model instances are loaded lazily on first use and evicted after
//! [`DEFAULT_IDLE_TTL`] (120 s) or immediately via [`SidecarRuntime::unload_all`].

use crate::idle_guard::{IdleGuard, DEFAULT_IDLE_TTL};
use crate::model2vec::Model2VecProvider;
use crate::models::{find_model_spec, model_status_in, models_dir, ModelStatus};
use crate::tiers::{
    DisabledSlmProvider, EmbeddingProvider, HashEmbeddingProvider, LexicalRerankerProvider,
    RerankerProvider, SlmProvider, ONNX_FEATURE_ENABLED, SLM_FEATURE_ENABLED,
};
use crate::SidecarError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Runtime health snapshot exposed by `pctx sidecar status` and `/api/sidecar/models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarRuntimeStatus {
    /// `"active"` | `"idle_unloaded"` | `"not_installed"`
    pub state: String,
    /// `"pure-rust-safetensors"` | `"rust-hash-baseline"` | `"tract-onnx"` | `"candle-gguf"`
    pub backend: String,
    pub loaded: bool,
    pub model2vec_installed: bool,
    pub onnx_feature: bool,
    pub slm_feature: bool,
    pub calls: u64,
    pub avg_latency_ms: f64,
    pub estimated_ram_mb: f64,
    pub idle_ttl_secs: u64,
    pub idle_secs: Option<f64>,
    pub models_dir: String,
}

/// Real benchmark summary emitted by `pctx sidecar bench`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarBenchResult {
    pub backend: String,
    pub model: String,
    pub dimensions: usize,
    pub iterations: usize,
    pub load_ms: f64,
    pub avg_embed_ms: f64,
    pub p95_embed_ms: f64,
    pub estimated_ram_mb: f64,
    pub slm_backend: String,
    pub slm_available: bool,
    pub sample_cosine_similar_vs_unrelated: (f32, f32),
}

struct LoadedEmbedder {
    provider: Arc<dyn EmbeddingProvider>,
    backend: &'static str,
    estimated_ram_mb: f64,
}

/// Managed sidecar runtime with lazy loading, idle eviction, and latency metrics.
pub struct SidecarRuntime {
    base_dir: PathBuf,
    embedder: IdleGuard<LoadedEmbedder>,
    reranker: IdleGuard<Arc<dyn RerankerProvider>>,
    slm: IdleGuard<Arc<dyn SlmProvider>>,
    calls: AtomicU64,
    total_latency_us: AtomicU64,
}

impl SidecarRuntime {
    /// Create a runtime pointing at `models_dir()` with the default 120s idle TTL.
    pub fn new() -> Self {
        Self::with_dir_and_ttl(models_dir(), DEFAULT_IDLE_TTL)
    }

    /// Create a runtime pointing at an explicit `base_dir` and `ttl`.
    pub fn with_dir_and_ttl(base_dir: PathBuf, ttl: Duration) -> Self {
        let dir_for_emb = base_dir.clone();
        let embedder = IdleGuard::new(ttl, move || {
            match Model2VecProvider::load_from_dir(&dir_for_emb) {
                Ok(m2v) => {
                    let ram = m2v.estimated_ram_mb();
                    Ok(LoadedEmbedder {
                        provider: Arc::new(m2v),
                        backend: "pure-rust-safetensors",
                        estimated_ram_mb: ram,
                    })
                }
                Err(err) => {
                    tracing::debug!(error = %err, "model2vec unavailable; falling back to rust-hash-baseline");
                    Ok(LoadedEmbedder {
                        provider: Arc::new(HashEmbeddingProvider::default()),
                        backend: "rust-hash-baseline",
                        estimated_ram_mb: 0.1,
                    })
                }
            }
        });

        let reranker = IdleGuard::new(ttl, || {
            let r: Arc<dyn RerankerProvider> = Arc::new(LexicalRerankerProvider);
            Ok(r)
        });

        let slm = IdleGuard::new(ttl, || {
            let s: Arc<dyn SlmProvider> = Arc::new(DisabledSlmProvider);
            Ok(s)
        });

        Self {
            base_dir,
            embedder,
            reranker,
            slm,
            calls: AtomicU64::new(0),
            total_latency_us: AtomicU64::new(0),
        }
    }

    /// Compute an L2-normalized embedding for `text`, lazily loading the model if needed.
    pub fn embed(&self, text: &str) -> Result<(Vec<f32>, &'static str), SidecarError> {
        let t0 = Instant::now();
        let loaded = self.embedder.get_or_load()?;
        let vec = loaded.provider.embed(text)?;
        let elapsed_us = t0.elapsed().as_micros() as u64;
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.total_latency_us
            .fetch_add(elapsed_us, Ordering::Relaxed);
        Ok((vec, loaded.backend))
    }

    /// Rerank candidate documents against `query`.
    pub fn rerank(&self, query: &str, docs: &[&str]) -> Result<Vec<(usize, f32)>, SidecarError> {
        let r = self.reranker.get_or_load()?;
        r.rerank(query, docs)
    }

    /// Attempt a short Tier 3 SLM completion when available.
    pub fn complete_short(&self, prompt: &str, max_tokens: usize) -> Result<String, SidecarError> {
        let capped = max_tokens.min(256);
        let s = self.slm.get_or_load()?;
        s.complete(prompt, capped)
    }

    /// Evict any model whose idle TTL has elapsed.
    pub fn maybe_unload_idle(&self) -> bool {
        let a = self.embedder.maybe_unload();
        let b = self.reranker.maybe_unload();
        let c = self.slm.maybe_unload();
        a || b || c
    }

    /// Immediately unload all resident model instances from memory.
    /// Returns `true` if at least one model was resident and evicted.
    pub fn unload_all(&self) -> bool {
        let a = self.embedder.unload_now();
        let b = self.reranker.unload_now();
        let c = self.slm.unload_now();
        a || b || c
    }

    /// Report current runtime state, backend, latency, and memory usage.
    pub fn status(&self) -> SidecarRuntimeStatus {
        let m2v_installed = find_model_spec("model2vec")
            .map(|spec| {
                matches!(
                    model_status_in(&spec, &self.base_dir),
                    ModelStatus::Installed { .. }
                )
            })
            .unwrap_or(false);

        let loaded = self.embedder.is_loaded();
        let idle_secs = self.embedder.idle_elapsed().map(|d| d.as_secs_f64());
        let (state, backend, estimated_ram_mb) = if loaded {
            if let Ok(inst) = self.embedder.get_or_load() {
                (
                    "active".to_string(),
                    inst.backend.to_string(),
                    inst.estimated_ram_mb,
                )
            } else {
                (
                    "idle_unloaded".to_string(),
                    "rust-hash-baseline".to_string(),
                    0.0,
                )
            }
        } else if m2v_installed {
            (
                "idle_unloaded".to_string(),
                "pure-rust-safetensors".to_string(),
                0.0,
            )
        } else {
            (
                "not_installed".to_string(),
                "rust-hash-baseline".to_string(),
                0.0,
            )
        };

        let calls = self.calls.load(Ordering::Relaxed);
        let total_us = self.total_latency_us.load(Ordering::Relaxed);
        let avg_latency_ms = if calls > 0 {
            (total_us as f64 / calls as f64) / 1000.0
        } else {
            0.0
        };

        SidecarRuntimeStatus {
            state,
            backend,
            loaded,
            model2vec_installed: m2v_installed,
            onnx_feature: ONNX_FEATURE_ENABLED,
            slm_feature: SLM_FEATURE_ENABLED,
            calls,
            avg_latency_ms,
            estimated_ram_mb,
            idle_ttl_secs: self.embedder.ttl().as_secs(),
            idle_secs,
            models_dir: self.base_dir.display().to_string(),
        }
    }

    /// Run a real embedding benchmark and report load time, latency, and RAM.
    pub fn bench(&self, iterations: usize) -> Result<SidecarBenchResult, SidecarError> {
        let iters = iterations.max(1);
        let _ = self.embedder.unload_now();

        let t_load = Instant::now();
        let loaded = self.embedder.get_or_load()?;
        let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

        let samples = [
            "fix authentication token refresh bug in rust daemon",
            "oauth session token expiration and renewal handler",
            "chocolate cake baking temperature and oven timer",
        ];

        let mut timings_ms = Vec::with_capacity(iters);
        for i in 0..iters {
            let text = samples[i % samples.len()];
            let t0 = Instant::now();
            let _ = loaded.provider.embed(text)?;
            timings_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        timings_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg_embed_ms = timings_ms.iter().sum::<f64>() / timings_ms.len() as f64;
        let p95_idx = ((timings_ms.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(timings_ms.len() - 1);
        let p95_embed_ms = timings_ms[p95_idx];

        let v_q = loaded.provider.embed(samples[0])?;
        let v_sim = loaded.provider.embed(samples[1])?;
        let v_diff = loaded.provider.embed(samples[2])?;
        let cos_sim: f32 = v_q.iter().zip(v_sim.iter()).map(|(a, b)| a * b).sum();
        let cos_diff: f32 = v_q.iter().zip(v_diff.iter()).map(|(a, b)| a * b).sum();

        let slm_available = self
            .slm
            .get_or_load()
            .map(|s| s.is_available())
            .unwrap_or(false);
        let slm_backend = if slm_available {
            "candle-gguf"
        } else if SLM_FEATURE_ENABLED {
            "slm-not-installed"
        } else {
            "disabled"
        };

        Ok(SidecarBenchResult {
            backend: loaded.backend.to_string(),
            model: loaded.provider.model_name().to_string(),
            dimensions: loaded.provider.dimensions(),
            iterations: iters,
            load_ms,
            avg_embed_ms,
            p95_embed_ms,
            estimated_ram_mb: loaded.estimated_ram_mb,
            slm_backend: slm_backend.to_string(),
            slm_available,
            sample_cosine_similar_vs_unrelated: (cos_sim, cos_diff),
        })
    }
}

impl Default for SidecarRuntime {
    fn default() -> Self {
        Self::new()
    }
}
