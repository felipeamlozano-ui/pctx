//! Real model cache, SHA-256 verification, and HTTP(S) download helpers for `pctx-sidecar`.
//!
//! Models are cached in `PCTX_MODELS_DIR` if set, otherwise `~/.pctx/models/`.
//! Downloads use a `.part` temporary file and verify SHA-256 before atomically
//! renaming into place so corrupted artifacts are never left in the cache.

use crate::probe::ProbeRecommendation;
use crate::SidecarError;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Logical tier of a sidecar model artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Embedding,
    Reranker,
    Slm,
}

impl std::fmt::Display for ModelTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelTier::Embedding => write!(f, "embedding"),
            ModelTier::Reranker => write!(f, "reranker"),
            ModelTier::Slm => write!(f, "slm"),
        }
    }
}

/// Catalog entry describing a downloadable sidecar model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub tier: ModelTier,
    pub url: String,
    pub filename: String,
    /// Optional expected lowercase hex SHA-256 digest.
    /// When `Some`, downloads and cache checks verify against this digest.
    pub sha256: Option<String>,
    /// Optional URL for a companion `tokenizer.json` artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer_url: Option<String>,
    /// Optional expected lowercase hex SHA-256 digest for `tokenizer.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer_sha256: Option<String>,
    pub approx_mb: u64,
}

/// On-disk status of a recommended model artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelStatus {
    Installed {
        id: String,
        path: PathBuf,
        bytes: u64,
        sha256: String,
        sha256_ok: bool,
    },
    Corrupted {
        id: String,
        path: PathBuf,
        bytes: u64,
        expected_sha256: String,
        actual_sha256: String,
    },
    Missing {
        id: String,
        expected_path: PathBuf,
    },
}

/// Resolve the local model cache directory.
///
/// Precedence:
/// 1. `PCTX_MODELS_DIR` environment variable (if set and non-empty).
/// 2. `$HOME/.pctx/models` (or `%USERPROFILE%\.pctx\models` on Windows).
/// 3. Relative `.pctx/models` fallback if neither home variable is set.
pub fn models_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("PCTX_MODELS_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(".pctx").join("models");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(".pctx").join("models");
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(".pctx").join("models");
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(".pctx").join("models");
            }
        }
    }

    PathBuf::from(".pctx").join("models")
}

/// Return the canonical per-model directory `<base>/<model_id>`.
pub fn model_subdir(base_dir: &Path, id: &str) -> PathBuf {
    base_dir.join(id)
}

/// Resolve an already-installed model weight path, checking `<base>/<id>/<filename>`
/// first and falling back to the legacy flat `<base>/<filename>` layout.
pub fn resolve_model_path(spec: &ModelSpec, base_dir: &Path) -> PathBuf {
    let nested = model_subdir(base_dir, &spec.id).join(&spec.filename);
    if nested.is_file() {
        return nested;
    }
    let flat = base_dir.join(&spec.filename);
    if flat.is_file() {
        return flat;
    }
    nested
}

/// Resolve the companion `tokenizer.json` path for `spec`.
pub fn resolve_tokenizer_path(spec: &ModelSpec, base_dir: &Path) -> PathBuf {
    let nested = model_subdir(base_dir, &spec.id).join("tokenizer.json");
    if nested.is_file() {
        return nested;
    }
    let flat = base_dir.join(format!("{}-tokenizer.json", spec.id));
    if flat.is_file() {
        return flat;
    }
    nested
}

/// Built-in model catalog aligned with [`crate::probe::classify_hardware`].
///
/// Checksums are pinned to the HuggingFace LFS SHA-256 digests so downloads
/// and local cache checks reject tampered or truncated artifacts.
pub fn model_catalog() -> Vec<ModelSpec> {
    vec![
        ModelSpec {
            id: "model2vec".to_string(),
            tier: ModelTier::Embedding,
            url: "https://huggingface.co/minishlab/potion-base-8M/resolve/main/model.safetensors"
                .to_string(),
            filename: "model2vec-potion-base-8m.safetensors".to_string(),
            sha256: Some(
                "f65d0f325faadc1e121c319e2faa41170d3fa07d8c89abd48ca5358d9a223de2".to_string(),
            ),
            tokenizer_url: Some(
                "https://huggingface.co/minishlab/potion-base-8M/resolve/main/tokenizer.json"
                    .to_string(),
            ),
            tokenizer_sha256: Some(
                "e67e803f624fb4d67dea1c730d06e1067e1b14d830e2c2202569e3ef0f70bb50".to_string(),
            ),
            approx_mb: 29,
        },
        ModelSpec {
            id: "multilingual-e5-small".to_string(),
            tier: ModelTier::Embedding,
            url: "https://huggingface.co/Xenova/multilingual-e5-small/resolve/main/onnx/model_quantized.onnx".to_string(),
            filename: "multilingual-e5-small-int8.onnx".to_string(),
            sha256: Some(
                "f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193".to_string(),
            ),
            tokenizer_url: Some(
                "https://huggingface.co/Xenova/multilingual-e5-small/resolve/main/tokenizer.json"
                    .to_string(),
            ),
            tokenizer_sha256: Some(
                "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39".to_string(),
            ),
            approx_mb: 113,
        },
        ModelSpec {
            id: "minilm-reranker".to_string(),
            tier: ModelTier::Reranker,
            url: "https://huggingface.co/Xenova/ms-marco-MiniLM-L-6-v2/resolve/main/onnx/model_quantized.onnx".to_string(),
            filename: "minilm-l6-reranker-int8.onnx".to_string(),
            sha256: Some(
                "e9d8ebf845c413e981c175bfe49a3bfa9b3dcce2a3ba54875ee5df5a58639fbe".to_string(),
            ),
            tokenizer_url: Some(
                "https://huggingface.co/Xenova/ms-marco-MiniLM-L-6-v2/resolve/main/tokenizer.json"
                    .to_string(),
            ),
            tokenizer_sha256: Some(
                "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66".to_string(),
            ),
            approx_mb: 22,
        },
        ModelSpec {
            id: "smollm2-360m-q4".to_string(),
            tier: ModelTier::Slm,
            url: "https://huggingface.co/bartowski/SmolLM2-360M-Instruct-GGUF/resolve/main/SmolLM2-360M-Instruct-Q4_K_M.gguf".to_string(),
            filename: "smollm2-360m-instruct-q4_k_m.gguf".to_string(),
            sha256: Some(
                "2fa3f013dcdd7b99f9b237717fa0b12d75bbb89984cc1274be1471a465bac9c2".to_string(),
            ),
            tokenizer_url: Some(
                "https://huggingface.co/HuggingFaceTB/SmolLM2-360M-Instruct/resolve/main/tokenizer.json"
                    .to_string(),
            ),
            tokenizer_sha256: Some(
                "9ca9acddb6525a194ec8ac7a87f24fbba7232a9a15ffa1af0c1224fcd888e47c".to_string(),
            ),
            approx_mb: 258,
        },
        ModelSpec {
            id: "gemma-3-1b-q4".to_string(),
            tier: ModelTier::Slm,
            url: "https://huggingface.co/bartowski/google_gemma-3-1b-it-GGUF/resolve/main/google_gemma-3-1b-it-Q4_K_M.gguf".to_string(),
            filename: "gemma-3-1b-it-q4_k_m.gguf".to_string(),
            sha256: Some(
                "12bf0fff8815d5f73a3c9b586bd8fee8e7b248c935de70dec367679873d0f29d".to_string(),
            ),
            tokenizer_url: None,
            tokenizer_sha256: None,
            approx_mb: 769,
        },
    ]
}

/// Look up the [`ModelSpec`] for a model ID from [`model_catalog`].
pub fn find_model_spec(id: &str) -> Option<ModelSpec> {
    model_catalog().into_iter().find(|s| s.id == id)
}

/// Return the ordered list of [`ModelSpec`] entries recommended by `rec`.
pub fn recommended_models(rec: &ProbeRecommendation) -> Vec<ModelSpec> {
    let catalog = model_catalog();
    let mut specs = Vec::new();
    let mut push_id = |id: &str| {
        if let Some(spec) = catalog.iter().find(|s| s.id == id) {
            specs.push(spec.clone());
        }
    };

    push_id(&rec.embedding_model);
    push_id(&rec.reranker_model);
    if let Some(ref slm) = rec.slm_model {
        push_id(slm);
    }

    specs
}

/// Inspect cache status for a single [`ModelSpec`] inside `dir`.
pub fn model_status_in(spec: &ModelSpec, dir: &Path) -> ModelStatus {
    let path = resolve_model_path(spec, dir);
    let meta = match fs::metadata(&path) {
        Ok(m) if m.is_file() => m,
        _ => {
            return ModelStatus::Missing {
                id: spec.id.clone(),
                expected_path: path,
            };
        }
    };

    let bytes = meta.len();
    let actual_sha256 = match sha256_file(&path) {
        Ok(h) => h,
        Err(_) => {
            return ModelStatus::Corrupted {
                id: spec.id.clone(),
                path,
                bytes,
                expected_sha256: spec.sha256.clone().unwrap_or_default(),
                actual_sha256: String::new(),
            };
        }
    };

    if let Some(ref expected) = spec.sha256 {
        if !actual_sha256.eq_ignore_ascii_case(expected) {
            return ModelStatus::Corrupted {
                id: spec.id.clone(),
                path,
                bytes,
                expected_sha256: expected.to_ascii_lowercase(),
                actual_sha256,
            };
        }
    }

    ModelStatus::Installed {
        id: spec.id.clone(),
        path,
        bytes,
        sha256: actual_sha256,
        sha256_ok: true,
    }
}

/// Inspect cache status for all models recommended by `rec` in [`models_dir`].
pub fn list_model_status(rec: &ProbeRecommendation) -> Vec<ModelStatus> {
    list_model_status_in(rec, &models_dir())
}

/// Inspect cache status for all models recommended by `rec` in `dir`.
pub fn list_model_status_in(rec: &ProbeRecommendation, dir: &Path) -> Vec<ModelStatus> {
    recommended_models(rec)
        .into_iter()
        .map(|spec| model_status_in(&spec, dir))
        .collect()
}

/// Verify a downloaded `.part` file against `spec.sha256` (when set) and
/// atomically rename it to `final_path`.
///
/// On checksum mismatch, `part_path` is deleted so no corrupted file remains.
pub fn verify_and_commit(
    spec: &ModelSpec,
    part_path: &Path,
    final_path: &Path,
) -> Result<ModelStatus, SidecarError> {
    let actual_sha256 = sha256_file(part_path)?;
    if let Some(ref expected) = spec.sha256 {
        if !actual_sha256.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(part_path);
            return Err(SidecarError::LoadFailed(format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                spec.id,
                expected.to_ascii_lowercase(),
                actual_sha256
            )));
        }
    }

    fs::rename(part_path, final_path).map_err(|e| {
        let _ = fs::remove_file(part_path);
        SidecarError::LoadFailed(format!(
            "failed to commit {} to {}: {e}",
            part_path.display(),
            final_path.display()
        ))
    })?;

    let bytes = fs::metadata(final_path).map(|m| m.len()).unwrap_or(0);
    Ok(ModelStatus::Installed {
        id: spec.id.clone(),
        path: final_path.to_path_buf(),
        bytes,
        sha256: actual_sha256,
        sha256_ok: true,
    })
}

fn curl_download_verified(
    id: &str,
    url: &str,
    expected_sha256: Option<&str>,
    final_path: &Path,
) -> Result<(), SidecarError> {
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            SidecarError::LoadFailed(format!(
                "failed to create directory {}: {e}",
                parent.display()
            ))
        })?;
    }

    if final_path.is_file() {
        if let Some(expected) = expected_sha256 {
            if let Ok(actual) = sha256_file(final_path) {
                if actual.eq_ignore_ascii_case(expected) {
                    return Ok(());
                }
            }
        } else {
            return Ok(());
        }
    }

    let part_path = final_path.with_extension(format!(
        "{}.part",
        final_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin")
    ));

    let output = Command::new("curl")
        .arg("--fail")
        .arg("--location")
        .arg("--silent")
        .arg("--show-error")
        .arg("--output")
        .arg(&part_path)
        .arg(url)
        .output()
        .map_err(|e| SidecarError::LoadFailed(format!("failed to invoke curl: {e}")))?;

    if !output.status.success() {
        let _ = fs::remove_file(&part_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SidecarError::LoadFailed(format!(
            "download failed for {} ({}): {}",
            id,
            url,
            stderr.trim()
        )));
    }

    let actual_sha256 = sha256_file(&part_path)?;
    if let Some(expected) = expected_sha256 {
        if !actual_sha256.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&part_path);
            return Err(SidecarError::LoadFailed(format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                id,
                expected.to_ascii_lowercase(),
                actual_sha256
            )));
        }
    }

    fs::rename(&part_path, final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        SidecarError::LoadFailed(format!(
            "failed to commit {} to {}: {e}",
            part_path.display(),
            final_path.display()
        ))
    })?;

    Ok(())
}

/// Download `spec` (and its companion `tokenizer.json` if configured) into
/// `dest_dir/<model_id>/` via `curl`, verifying SHA-256 before committing.
///
/// If a valid copy is already installed (nested or legacy flat layout), it is
/// reused without re-downloading.
pub fn pull_model(spec: &ModelSpec, dest_dir: &Path) -> Result<ModelStatus, SidecarError> {
    let model_dir = model_subdir(dest_dir, &spec.id);
    fs::create_dir_all(&model_dir).map_err(|e| {
        SidecarError::LoadFailed(format!(
            "failed to create models directory {}: {e}",
            model_dir.display()
        ))
    })?;

    let status = match model_status_in(spec, dest_dir) {
        existing @ ModelStatus::Installed { .. } => existing,
        _ => {
            let final_path = model_dir.join(&spec.filename);
            let part_path = model_dir.join(format!("{}.part", spec.filename));

            let output = Command::new("curl")
                .arg("--fail")
                .arg("--location")
                .arg("--silent")
                .arg("--show-error")
                .arg("--output")
                .arg(&part_path)
                .arg(&spec.url)
                .output()
                .map_err(|e| SidecarError::LoadFailed(format!("failed to invoke curl: {e}")))?;

            if !output.status.success() {
                let _ = fs::remove_file(&part_path);
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(SidecarError::LoadFailed(format!(
                    "download failed for {} ({}): {}",
                    spec.id,
                    spec.url,
                    stderr.trim()
                )));
            }

            verify_and_commit(spec, &part_path, &final_path)?
        }
    };

    if let Some(ref tok_url) = spec.tokenizer_url {
        let tok_path = model_dir.join("tokenizer.json");
        curl_download_verified(
            &format!("{}/tokenizer.json", spec.id),
            tok_url,
            spec.tokenizer_sha256.as_deref(),
            &tok_path,
        )?;
    }

    Ok(status)
}

/// Download all models recommended by `rec` into `dest_dir`.
pub fn pull_recommended(
    rec: &ProbeRecommendation,
    dest_dir: &Path,
) -> Vec<Result<ModelStatus, SidecarError>> {
    recommended_models(rec)
        .iter()
        .map(|spec| pull_model(spec, dest_dir))
        .collect()
}

/// Compute the lowercase hex SHA-256 digest of a file using streaming reads.
pub fn sha256_file(path: &Path) -> Result<String, SidecarError> {
    let mut file = File::open(path).map_err(|e| {
        SidecarError::LoadFailed(format!(
            "failed to open {} for hashing: {e}",
            path.display()
        ))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| {
            SidecarError::LoadFailed(format!(
                "failed to read {} for hashing: {e}",
                path.display()
            ))
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

/// Compute the lowercase hex SHA-256 digest of an in-memory byte slice.
pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust FIPS 180-4 SHA-256 (zero external dependencies)
// ---------------------------------------------------------------------------

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: SHA256_INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_len += input.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while input.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&input[..64]);
            self.compress(&block);
            input = &input[64..];
        }
        if !input.is_empty() {
            self.buf[..input.len()].copy_from_slice(input);
            self.buf_len = input.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len * 8;
        self.update(&[0x80]);
        if self.buf_len > 56 {
            let pad = [0u8; 64];
            let rem = 64 - self.buf_len;
            self.update(&pad[..rem]);
        }
        let pad_len = 56 - self.buf_len;
        if pad_len > 0 {
            let pad = [0u8; 56];
            self.update(&pad[..pad_len]);
        }
        self.update(&bit_len.to_be_bytes());

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{classify_hardware, HardwareInfo};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "pctx_sidecar_models_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn sha256_matches_nist_test_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn verify_and_commit_accepts_valid_and_rejects_mismatch() {
        let dir = make_temp_dir("verify");
        let payload = b"hello model weights";
        let valid_hash = sha256_bytes(payload);

        let good_spec = ModelSpec {
            id: "test-model".to_string(),
            tier: ModelTier::Embedding,
            url: "https://example.invalid/model.bin".to_string(),
            filename: "good.bin".to_string(),
            sha256: Some(valid_hash.clone()),
            tokenizer_url: None,
            tokenizer_sha256: None,
            approx_mb: 1,
        };
        let part_good = dir.join("good.bin.part");
        let final_good = dir.join("good.bin");
        fs::write(&part_good, payload).unwrap();

        let status = verify_and_commit(&good_spec, &part_good, &final_good).unwrap();
        assert!(!part_good.exists());
        assert!(final_good.exists());
        assert_eq!(
            status,
            ModelStatus::Installed {
                id: "test-model".to_string(),
                path: final_good.clone(),
                bytes: payload.len() as u64,
                sha256: valid_hash,
                sha256_ok: true,
            }
        );

        let bad_spec = ModelSpec {
            sha256: Some("0".repeat(64)),
            filename: "bad.bin".to_string(),
            ..good_spec
        };
        let part_bad = dir.join("bad.bin.part");
        let final_bad = dir.join("bad.bin");
        fs::write(&part_bad, b"tampered").unwrap();

        let err = verify_and_commit(&bad_spec, &part_bad, &final_bad).unwrap_err();
        assert!(err.to_string().contains("SHA-256 mismatch"));
        assert!(!part_bad.exists(), "tampered .part file must be removed");
        assert!(!final_bad.exists(), "corrupted file must not be committed");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_model_status_distinguishes_missing_installed_and_corrupted() {
        let dir = make_temp_dir("status");
        let rec = classify_hardware(&HardwareInfo {
            total_ram_mb: 16 * 1024,
            free_ram_mb: 10 * 1024,
            cpu_cores: 8,
            avx2: true,
            ..HardwareInfo::default()
        });
        let specs = recommended_models(&rec);
        assert_eq!(specs.len(), 3);

        // Catalog entries now pin real HuggingFace LFS SHA-256 digests, so arbitrary
        // bytes on disk must be flagged as Corrupted.
        let emb_path = dir.join(&specs[0].filename);
        fs::write(&emb_path, b"embedding bytes").unwrap();

        let statuses = list_model_status_in(&rec, &dir);
        assert_eq!(statuses.len(), 3);
        assert!(matches!(
            &statuses[0],
            ModelStatus::Corrupted { id, .. } if id == "multilingual-e5-small"
        ));
        assert!(matches!(
            &statuses[1],
            ModelStatus::Missing { id, .. } if id == "minilm-reranker"
        ));
        assert!(matches!(
            &statuses[2],
            ModelStatus::Missing { id, .. } if id == "smollm2-360m-q4"
        ));

        // Verify Installed detection when the pinned checksum matches.
        let mut pinned = specs[0].clone();
        pinned.sha256 = Some(sha256_bytes(b"embedding bytes"));
        let installed = model_status_in(&pinned, &dir);
        assert!(matches!(
            installed,
            ModelStatus::Installed { ref id, sha256_ok: true, .. } if id == "multilingual-e5-small"
        ));

        // Verify every catalog entry pins a valid 64-char lowercase hex SHA-256 digest.
        for spec in model_catalog() {
            let digest = spec.sha256.expect("catalog model must pin sha256");
            assert_eq!(digest.len(), 64, "invalid sha256 length for {}", spec.id);
            assert!(
                digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid sha256 hex for {}",
                spec.id
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
