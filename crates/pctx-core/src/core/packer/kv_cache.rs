use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::core::ast::cache::{blake3_hash, Blake3Hash};
use crate::core::packer::knapsack::{SelectedUnit, Tier};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedBlock {
    pub tier: Tier,
    pub key: String,
    pub tokens: usize,
    pub block_hash: Blake3Hash,
    pub prefix_hash: Blake3Hash,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedContext {
    pub blocks: Vec<PackedBlock>,
    pub total_tokens: usize,
    pub prefix_cache_hit_ratio: f64,
    pub serialized: String,
}

/// Canonical KV Prefix Cache-aware packer using `BTreeMap` for 100% deterministic
/// ordering regardless of insertion order.
#[derive(Debug, Clone, Default)]
pub struct KvPrefixPacker;

impl KvPrefixPacker {
    pub fn pack_canonical(
        units: &[SelectedUnit],
        prev_prefix_hashes: &[Blake3Hash],
    ) -> PackedContext {
        let mut ordered: BTreeMap<(u8, String), &SelectedUnit> = BTreeMap::new();
        for u in units {
            ordered.insert((u.tier as u8, u.path.clone()), u);
        }

        let mut blocks = Vec::with_capacity(ordered.len());
        let mut cumulative_hasher = blake3::Hasher::new();
        let mut total_tokens = 0usize;
        let mut cached_tokens = 0usize;
        let mut prefix_still_matching = true;
        let mut serialized = String::new();

        for (idx, ((_, key), unit)) in ordered.into_iter().enumerate() {
            let block_hash = blake3_hash(unit.content.as_bytes());
            cumulative_hasher.update(&block_hash);
            let prefix_hash = *cumulative_hasher.finalize().as_bytes();

            if prefix_still_matching {
                if prev_prefix_hashes.get(idx) == Some(&prefix_hash) {
                    cached_tokens += unit.tokens;
                } else {
                    prefix_still_matching = false;
                }
            }

            total_tokens += unit.tokens;
            if !serialized.is_empty() {
                serialized.push('\n');
            }
            serialized.push_str(&unit.content);

            blocks.push(PackedBlock {
                tier: unit.tier,
                key,
                tokens: unit.tokens,
                block_hash,
                prefix_hash,
                content: unit.content.clone(),
            });
        }

        let prefix_cache_hit_ratio = if total_tokens == 0 {
            0.0
        } else {
            cached_tokens as f64 / total_tokens as f64
        };

        PackedContext {
            blocks,
            total_tokens,
            prefix_cache_hit_ratio,
            serialized,
        }
    }
}
