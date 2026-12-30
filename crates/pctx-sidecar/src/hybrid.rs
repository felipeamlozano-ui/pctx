use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Default Reciprocal Rank Fusion smoothing constant `k`.
pub const DEFAULT_RRF_K: f64 = 60.0;

/// Single ranked hit from either FTS5 BM25 or cosine-similarity vector search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedHit {
    pub id: String,
    /// 1-based rank position within the source result list.
    pub rank: usize,
    pub score: f64,
}

impl RankedHit {
    pub fn new(id: impl Into<String>, rank: usize, score: f64) -> Self {
        Self {
            id: id.into(),
            rank: rank.max(1),
            score,
        }
    }
}

/// Fused search hit emitted by [`reciprocal_rank_fusion`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusedHit {
    pub id: String,
    pub rrf_score: f64,
    pub bm25_rank: Option<usize>,
    pub vector_rank: Option<usize>,
}

/// Combine FTS5 BM25 hits and vector cosine-similarity hits using
/// Reciprocal Rank Fusion (`sum(1.0 / (k + rank))`).
pub fn reciprocal_rank_fusion(
    bm25_hits: &[RankedHit],
    vector_hits: &[RankedHit],
    k: f64,
) -> Vec<FusedHit> {
    let k = if k.is_finite() && k > 0.0 {
        k
    } else {
        DEFAULT_RRF_K
    };

    let mut map: HashMap<&str, FusedHit> = HashMap::new();

    for hit in bm25_hits {
        let rank = hit.rank.max(1);
        let contrib = 1.0 / (k + rank as f64);
        let entry = map.entry(hit.id.as_str()).or_insert_with(|| FusedHit {
            id: hit.id.clone(),
            rrf_score: 0.0,
            bm25_rank: None,
            vector_rank: None,
        });
        entry.rrf_score += contrib;
        entry.bm25_rank = Some(entry.bm25_rank.map_or(rank, |prev| prev.min(rank)));
    }

    for hit in vector_hits {
        let rank = hit.rank.max(1);
        let contrib = 1.0 / (k + rank as f64);
        let entry = map.entry(hit.id.as_str()).or_insert_with(|| FusedHit {
            id: hit.id.clone(),
            rrf_score: 0.0,
            bm25_rank: None,
            vector_rank: None,
        });
        entry.rrf_score += contrib;
        entry.vector_rank = Some(entry.vector_rank.map_or(rank, |prev| prev.min(rank)));
    }

    let mut fused: Vec<FusedHit> = map.into_values().collect();
    fused.sort_by(|a, b| {
        b.rrf_score
            .partial_cmp(&a.rrf_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
    fused
}

/// Compute cosine similarity between two equal-length float vectors.
/// Returns `0.0` if vectors differ in length, are empty, or have zero norm.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f32;
    let mut norm_a = 0.0_f32;
    let mut norm_b = 0.0_f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom == 0.0 {
        0.0
    } else {
        dot / denom
    }
}

/// Encode an `f32` embedding into a self-contained quantized `i8` BLOB for SQLite
/// `semantic_embeddings` (schema v5): 4-byte little-endian `f32` scale header followed
/// by signed `i8` values stored as raw bytes.
pub fn encode_i8(vec: &[f32]) -> Vec<u8> {
    let (raw, scale) = encode_i8_raw(vec);
    let mut out = Vec::with_capacity(4 + raw.len());
    out.extend_from_slice(&scale.to_le_bytes());
    out.extend_from_slice(&raw);
    out
}

/// Decode a self-contained quantized `i8` BLOB produced by [`encode_i8`] back to `Vec<f32>`.
pub fn decode_i8(blob: &[u8]) -> Vec<f32> {
    if blob.len() < 4 {
        return Vec::new();
    }
    let scale = f32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]);
    decode_i8_raw(&blob[4..], scale)
}

/// Symmetric `i8` quantization returning `(quantized_bytes, scale)`.
/// Useful when SQLite stores `scale` in a separate column.
pub fn encode_i8_raw(vec: &[f32]) -> (Vec<u8>, f32) {
    let max_abs = vec.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
    let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 1.0 };
    let bytes = vec
        .iter()
        .map(|v| (v / scale).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect();
    (bytes, scale)
}

/// Dequantize raw `i8` bytes using an explicit `scale`.
pub fn decode_i8_raw(raw: &[u8], scale: f32) -> Vec<f32> {
    raw.iter().map(|&b| (b as i8) as f32 * scale).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_boosts_documents_present_in_both_lists() {
        let bm25 = vec![
            RankedHit::new("doc_a", 1, 12.0),
            RankedHit::new("doc_b", 2, 10.0),
            RankedHit::new("doc_c", 3, 8.0),
        ];
        let vec_hits = vec![
            RankedHit::new("doc_d", 1, 0.95),
            RankedHit::new("doc_b", 2, 0.91),
            RankedHit::new("doc_a", 3, 0.85),
        ];

        let fused = reciprocal_rank_fusion(&bm25, &vec_hits, DEFAULT_RRF_K);
        // doc_b is rank 2 in both -> 2/(60+2) = 0.032258...
        // doc_a is rank 1 and 3 -> 1/61 + 1/63 = 0.032266...
        assert_eq!(fused[0].id, "doc_a");
        assert_eq!(fused[0].bm25_rank, Some(1));
        assert_eq!(fused[0].vector_rank, Some(3));
        assert_eq!(fused[1].id, "doc_b");
        assert_eq!(fused[1].bm25_rank, Some(2));
        assert_eq!(fused[1].vector_rank, Some(2));
        assert!(fused[0].rrf_score > fused[2].rrf_score);
        assert_eq!(fused.len(), 4);
    }

    #[test]
    fn i8_quantization_roundtrip_preserves_cosine_similarity() {
        let original = vec![0.12_f32, -0.85, 0.44, 0.0, -0.33, 0.97, 0.05, -0.61];
        let blob = encode_i8(&original);
        assert_eq!(blob.len(), 4 + original.len());

        let decoded = decode_i8(&blob);
        assert_eq!(decoded.len(), original.len());

        for (a, b) in original.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 0.02, "expected {a} ~= {b}");
        }
        let sim = cosine_similarity(&original, &decoded);
        assert!(sim > 0.999, "cosine similarity was {sim}");
    }

    #[test]
    fn i8_handles_zero_vector_and_short_blob() {
        let zeros = vec![0.0_f32; 4];
        let blob = encode_i8(&zeros);
        assert_eq!(decode_i8(&blob), zeros);
        assert!(decode_i8(&[1, 2]).is_empty());
        assert_eq!(cosine_similarity(&zeros, &zeros), 0.0);
    }
}
