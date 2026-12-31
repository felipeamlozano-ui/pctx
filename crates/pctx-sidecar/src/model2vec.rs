//! Pure-Rust Model2Vec (`minishlab/potion-base-8M`) inference runtime.
//!
//! Reads the `embeddings` `F32` tensor directly from `model.safetensors` and
//! the WordPiece vocabulary from `tokenizer.json`. Performs greedy longest-match
//! tokenization, row lookup, mean pooling, and L2 normalization with zero C++
//! dependencies.

use crate::models::{find_model_spec, models_dir, resolve_model_path, resolve_tokenizer_path};
use crate::tiers::EmbeddingProvider;
use crate::SidecarError;
use safetensors::{Dtype, SafeTensors};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Loaded in-memory Model2Vec model (`[vocab_size, dim]` row-major `f32`).
pub struct Model2VecProvider {
    model_id: String,
    vocab: HashMap<String, usize>,
    unk_id: Option<usize>,
    embeddings: Vec<f32>,
    vocab_size: usize,
    dims: usize,
    lowercase: bool,
    continuing_subword_prefix: String,
    weight_bytes: usize,
}

impl Model2VecProvider {
    /// Load Model2Vec from `models_dir()` (checking `<id>/` and legacy flat layout).
    pub fn load_default() -> Result<Self, SidecarError> {
        Self::load_from_dir(&models_dir())
    }

    /// Load Model2Vec from `base_dir`.
    pub fn load_from_dir(base_dir: &Path) -> Result<Self, SidecarError> {
        let spec = find_model_spec("model2vec")
            .ok_or_else(|| SidecarError::LoadFailed("model2vec missing from catalog".into()))?;
        let weights_path = resolve_model_path(&spec, base_dir);
        let tok_path = resolve_tokenizer_path(&spec, base_dir);
        Self::load_from_paths(&spec.id, &weights_path, &tok_path)
    }

    /// Load Model2Vec from explicit `weights_path` (`.safetensors`) and `tokenizer_path` (`tokenizer.json`).
    pub fn load_from_paths(
        model_id: &str,
        weights_path: &Path,
        tokenizer_path: &Path,
    ) -> Result<Self, SidecarError> {
        if !weights_path.is_file() {
            return Err(SidecarError::LoadFailed(format!(
                "model2vec weights not found at {}",
                weights_path.display()
            )));
        }
        if !tokenizer_path.is_file() {
            return Err(SidecarError::LoadFailed(format!(
                "model2vec tokenizer.json not found at {}",
                tokenizer_path.display()
            )));
        }

        let raw_tok = fs::read_to_string(tokenizer_path).map_err(|e| {
            SidecarError::LoadFailed(format!(
                "failed to read tokenizer {}: {e}",
                tokenizer_path.display()
            ))
        })?;
        let (vocab, unk_id, lowercase, continuing_subword_prefix) = parse_tokenizer_json(&raw_tok)?;

        let raw_weights = fs::read(weights_path).map_err(|e| {
            SidecarError::LoadFailed(format!(
                "failed to read safetensors {}: {e}",
                weights_path.display()
            ))
        })?;
        let weight_bytes = raw_weights.len();
        let tensors = SafeTensors::deserialize(&raw_weights).map_err(|e| {
            SidecarError::LoadFailed(format!("failed to parse safetensors header: {e}"))
        })?;
        let view = tensors.tensor("embeddings").map_err(|e| {
            SidecarError::LoadFailed(format!("missing 'embeddings' tensor in safetensors: {e}"))
        })?;

        if view.dtype() != Dtype::F32 {
            return Err(SidecarError::LoadFailed(format!(
                "expected F32 embeddings tensor, got {:?}",
                view.dtype()
            )));
        }
        let shape = view.shape();
        if shape.len() != 2 || shape[0] == 0 || shape[1] == 0 {
            return Err(SidecarError::LoadFailed(format!(
                "invalid embeddings tensor shape: {shape:?}"
            )));
        }
        let vocab_size = shape[0];
        let dims = shape[1];

        let data = view.data();
        let expected_bytes = vocab_size
            .checked_mul(dims)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| SidecarError::LoadFailed("embeddings tensor size overflow".into()))?;
        if data.len() != expected_bytes {
            return Err(SidecarError::LoadFailed(format!(
                "embeddings byte mismatch: expected {expected_bytes}, got {}",
                data.len()
            )));
        }

        let mut embeddings = Vec::with_capacity(vocab_size * dims);
        for chunk in data.as_chunks::<4>().0 {
            embeddings.push(f32::from_le_bytes(*chunk));
        }

        Ok(Self {
            model_id: model_id.to_string(),
            vocab,
            unk_id,
            embeddings,
            vocab_size,
            dims,
            lowercase,
            continuing_subword_prefix,
            weight_bytes,
        })
    }

    /// Build an in-memory instance directly (useful for unit tests).
    pub fn from_raw(
        vocab: HashMap<String, usize>,
        embeddings: Vec<f32>,
        dims: usize,
    ) -> Result<Self, SidecarError> {
        if dims == 0 || embeddings.is_empty() || !embeddings.len().is_multiple_of(dims) {
            return Err(SidecarError::InvalidInput(
                "invalid raw model2vec embedding buffer".into(),
            ));
        }
        let vocab_size = embeddings.len() / dims;
        let unk_id = vocab.get("[UNK]").copied();
        let weight_bytes = embeddings.len() * 4;
        Ok(Self {
            model_id: "model2vec-test".to_string(),
            vocab,
            unk_id,
            embeddings,
            vocab_size,
            dims,
            lowercase: true,
            continuing_subword_prefix: "##".to_string(),
            weight_bytes,
        })
    }

    /// Approximate resident memory footprint in MiB (weights + vocab map).
    pub fn estimated_ram_mb(&self) -> f64 {
        let vocab_bytes = self.vocab.len() * 64;
        (self.weight_bytes + vocab_bytes) as f64 / (1024.0 * 1024.0)
    }

    /// Number of tokens in the loaded vocabulary.
    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    /// Tokenize input text using greedy WordPiece longest-match.
    pub fn tokenize(&self, text: &str) -> Vec<usize> {
        let normalized = if self.lowercase {
            text.to_lowercase()
        } else {
            text.to_string()
        };

        let mut ids = Vec::new();
        for word in split_pretokens(&normalized) {
            if let Some(&id) = self.vocab.get(word) {
                if id < self.vocab_size {
                    ids.push(id);
                    continue;
                }
            }
            self.wordpiece_split(word, &mut ids);
        }
        ids
    }

    fn wordpiece_split(&self, word: &str, out: &mut Vec<usize>) {
        let chars: Vec<(usize, char)> = word.char_indices().collect();
        if chars.is_empty() {
            return;
        }
        let mut start = 0usize;
        let mut sub_ids = Vec::new();
        let mut buf = String::new();
        let mut matched_all = true;

        while start < chars.len() {
            let start_byte = chars[start].0;
            let mut end = chars.len();
            let mut found = None;

            while end > start {
                let end_byte = if end < chars.len() {
                    chars[end].0
                } else {
                    word.len()
                };
                buf.clear();
                if start > 0 {
                    buf.push_str(&self.continuing_subword_prefix);
                }
                buf.push_str(&word[start_byte..end_byte]);
                if let Some(&id) = self.vocab.get(buf.as_str()) {
                    if id < self.vocab_size {
                        found = Some((id, end));
                        break;
                    }
                }
                end -= 1;
            }

            if let Some((id, next_start)) = found {
                sub_ids.push(id);
                start = next_start;
            } else {
                matched_all = false;
                break;
            }
        }

        if matched_all {
            out.extend(sub_ids);
        } else if let Some(unk) = self.unk_id {
            if unk < self.vocab_size {
                out.push(unk);
            }
        }
    }
}

impl EmbeddingProvider for Model2VecProvider {
    fn model_name(&self) -> &str {
        &self.model_id
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, SidecarError> {
        let token_ids = self.tokenize(text);
        let mut pooled = vec![0.0_f32; self.dims];
        if token_ids.is_empty() {
            return Ok(pooled);
        }

        for &id in &token_ids {
            let offset = id * self.dims;
            let row = &self.embeddings[offset..offset + self.dims];
            for (dst, &val) in pooled.iter_mut().zip(row.iter()) {
                *dst += val;
            }
        }

        let inv_n = 1.0_f32 / (token_ids.len() as f32);
        let mut norm_sq = 0.0_f32;
        for v in &mut pooled {
            *v *= inv_n;
            norm_sq += *v * *v;
        }

        let norm = norm_sq.sqrt();
        if norm > 0.0 {
            let inv_norm = 1.0_f32 / norm;
            for v in &mut pooled {
                *v *= inv_norm;
            }
        }

        Ok(pooled)
    }
}

#[allow(clippy::type_complexity)]
fn parse_tokenizer_json(
    raw: &str,
) -> Result<(HashMap<String, usize>, Option<usize>, bool, String), SidecarError> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| SidecarError::LoadFailed(format!("invalid tokenizer.json: {e}")))?;

    let vocab_obj = val
        .get("model")
        .and_then(|m| m.get("vocab"))
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            SidecarError::LoadFailed("tokenizer.json missing model.vocab object".into())
        })?;

    let mut vocab = HashMap::with_capacity(vocab_obj.len());
    for (tok, id_val) in vocab_obj {
        if let Some(id) = id_val.as_u64() {
            vocab.insert(tok.clone(), id as usize);
        }
    }

    let unk_tok = val
        .get("model")
        .and_then(|m| m.get("unk_token"))
        .and_then(|u| u.as_str())
        .unwrap_or("[UNK]");
    let unk_id = vocab.get(unk_tok).copied();

    let lowercase = val
        .get("normalizer")
        .and_then(|n| n.get("lowercase"))
        .and_then(|b| b.as_bool())
        .unwrap_or(true);

    let prefix = val
        .get("model")
        .and_then(|m| m.get("continuing_subword_prefix"))
        .and_then(|s| s.as_str())
        .unwrap_or("##")
        .to_string();

    Ok((vocab, unk_id, lowercase, prefix))
}

fn split_pretokens(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;

    for (idx, ch) in input.char_indices() {
        if ch.is_whitespace() {
            if let Some(s) = start.take() {
                out.push(&input[s..idx]);
            }
        } else if ch.is_ascii_punctuation() {
            if let Some(s) = start.take() {
                out.push(&input[s..idx]);
            }
            out.push(&input[idx..idx + ch.len_utf8()]);
        } else if start.is_none() {
            start = Some(idx);
        }
    }

    if let Some(s) = start {
        out.push(&input[s..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model2vec_tokenizes_wordpiece_pools_and_normalizes() {
        let mut vocab = HashMap::new();
        vocab.insert("[UNK]".to_string(), 0);
        vocab.insert("rust".to_string(), 1);
        vocab.insert("##lang".to_string(), 2);
        vocab.insert("memory".to_string(), 3);

        // 4 x 4 embeddings
        let embeddings = vec![
            0.1, 0.0, 0.0, 0.0, // [UNK]
            1.0, 0.0, 0.0, 0.0, // rust
            0.0, 1.0, 0.0, 0.0, // ##lang
            0.0, 0.0, 1.0, 0.0, // memory
        ];

        let provider = Model2VecProvider::from_raw(vocab, embeddings, 4).unwrap();
        assert_eq!(provider.dimensions(), 4);
        assert_eq!(provider.tokenize("RustLang memory!"), vec![1, 2, 3, 0]);

        let vec_a = provider.embed("rust memory").unwrap();
        let vec_b = provider.embed("rust memory").unwrap();
        assert_eq!(vec_a, vec_b);
        let norm = vec_a.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
        assert!(vec_a[0] > 0.5 && vec_a[2] > 0.5);
    }
}
