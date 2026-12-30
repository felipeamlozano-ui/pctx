use crate::SidecarError;
use std::collections::HashSet;

/// Layer 2 embedding provider (e.g. ONNX INT8 `Model2Vec` or `multilingual-e5-small`).
pub trait EmbeddingProvider: Send + Sync {
    /// Human-readable model identifier.
    fn model_name(&self) -> &str;
    /// Output embedding vector dimensionality.
    fn dimensions(&self) -> usize;
    /// Compute an L2-normalized embedding vector for `text`.
    fn embed(&self, text: &str) -> Result<Vec<f32>, SidecarError>;
}

/// Layer 2 cross-encoder reranker provider (e.g. `MiniLM Reranker`).
pub trait RerankerProvider: Send + Sync {
    /// Human-readable model identifier.
    fn model_name(&self) -> &str;
    /// Score and sort candidate documents against `query`.
    /// Returns `(original_index, score)` ordered by descending score.
    fn rerank(&self, query: &str, docs: &[&str]) -> Result<Vec<(usize, f32)>, SidecarError>;
}

/// Layer 3 local SLM provider (e.g. GGUF Q4 `SmolLM2-360M` or `Gemma 3 1B`).
pub trait SlmProvider: Send + Sync {
    /// Human-readable model identifier.
    fn model_name(&self) -> &str;
    /// Whether this provider is active and able to run inference.
    fn is_available(&self) -> bool;
    /// Generate a completion for `prompt` capped at `max_tokens`.
    fn complete(&self, prompt: &str, max_tokens: usize) -> Result<String, SidecarError>;
}

/// Deterministic pure-Rust hashed-token embedding fallback (zero external downloads).
#[derive(Debug, Clone)]
pub struct HashEmbeddingProvider {
    dims: usize,
}

impl HashEmbeddingProvider {
    pub fn new(dims: usize) -> Self {
        Self { dims: dims.max(8) }
    }
}

impl Default for HashEmbeddingProvider {
    fn default() -> Self {
        Self::new(64)
    }
}

impl EmbeddingProvider for HashEmbeddingProvider {
    fn model_name(&self) -> &str {
        "rust-hash-baseline"
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, SidecarError> {
        let mut vec = vec![0.0_f32; self.dims];
        for token in tokenize_lower(text) {
            let h = fnv1a_64(token.as_bytes());
            let idx = (h as usize) % self.dims;
            let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
            vec[idx] += sign;
        }
        l2_normalize(&mut vec);
        Ok(vec)
    }
}

/// Deterministic pure-Rust lexical overlap reranker fallback.
#[derive(Debug, Default, Clone)]
pub struct LexicalRerankerProvider;

impl RerankerProvider for LexicalRerankerProvider {
    fn model_name(&self) -> &str {
        "rust-lexical-reranker"
    }

    fn rerank(&self, query: &str, docs: &[&str]) -> Result<Vec<(usize, f32)>, SidecarError> {
        let q_tokens: HashSet<String> = tokenize_lower(query).into_iter().collect();
        let q_lower = query.to_ascii_lowercase();

        let mut scored: Vec<(usize, f32)> = docs
            .iter()
            .enumerate()
            .map(|(idx, doc)| {
                if q_tokens.is_empty() {
                    return (idx, 0.0);
                }
                let d_tokens: HashSet<String> = tokenize_lower(doc).into_iter().collect();
                let overlap = q_tokens.intersection(&d_tokens).count() as f32;
                let union = q_tokens.union(&d_tokens).count().max(1) as f32;
                let jaccard = overlap / union;
                let recall = overlap / q_tokens.len() as f32;
                let phrase_bonus =
                    if !q_lower.is_empty() && doc.to_ascii_lowercase().contains(&q_lower) {
                        0.25
                    } else {
                        0.0
                    };
                let score = 0.4 * jaccard + 0.6 * recall + phrase_bonus;
                (idx, score)
            })
            .collect();

        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        Ok(scored)
    }
}

/// No-op Layer 3 SLM provider used on `Modest` hosts or when the `slm` feature is disabled.
#[derive(Debug, Default, Clone)]
pub struct DisabledSlmProvider;

impl SlmProvider for DisabledSlmProvider {
    fn model_name(&self) -> &str {
        "disabled"
    }

    fn is_available(&self) -> bool {
        false
    }

    fn complete(&self, _prompt: &str, _max_tokens: usize) -> Result<String, SidecarError> {
        Err(SidecarError::LayerDisabled(
            "Layer 3 SLM is disabled on this hardware profile".to_string(),
        ))
    }
}

/// Whether the crate was compiled with the optional `onnx` feature flag.
pub const ONNX_FEATURE_ENABLED: bool = cfg!(feature = "onnx");
/// Whether the crate was compiled with the optional `slm` feature flag.
pub const SLM_FEATURE_ENABLED: bool = cfg!(feature = "slm");

fn tokenize_lower(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn l2_normalize(vec: &mut [f32]) {
    let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in vec.iter_mut() {
            *x /= norm;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_embedding_is_deterministic_and_normalized() {
        let provider = HashEmbeddingProvider::new(32);
        let a = provider.embed("fix panic in parser").unwrap();
        let b = provider.embed("fix panic in parser").unwrap();
        assert_eq!(a.len(), 32);
        assert_eq!(a, b);
        let norm = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
    }

    #[test]
    fn lexical_reranker_orders_most_relevant_first() {
        let reranker = LexicalRerankerProvider;
        let docs = [
            "completely unrelated weather report",
            "database schema migration guide",
            "fix database schema error in sqlite",
        ];
        let ranked = reranker.rerank("database schema", &docs).unwrap();
        assert_eq!(ranked[0].0, 1);
        assert_eq!(ranked[1].0, 2);
        assert_eq!(ranked[2].0, 0);
        assert!(ranked[0].1 >= ranked[1].1);
        assert!(ranked[1].1 > ranked[2].1);
    }

    #[test]
    fn disabled_slm_returns_layer_disabled_error() {
        let slm = DisabledSlmProvider;
        assert!(!slm.is_available());
        assert!(matches!(
            slm.complete("hello", 32),
            Err(SidecarError::LayerDisabled(_))
        ));
    }
}
