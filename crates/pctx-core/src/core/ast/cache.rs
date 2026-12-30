use std::sync::Arc;

use dashmap::DashMap;

use crate::core::ports::{CacheStore, RepresentationMode, SkeletonOutput};

pub type Blake3Hash = [u8; 32];

#[inline]
pub fn blake3_hash(bytes: &[u8]) -> Blake3Hash {
    *blake3::hash(bytes).as_bytes()
}

#[derive(Debug, Default)]
pub struct AstCache {
    inner: DashMap<(Blake3Hash, RepresentationMode), Arc<SkeletonOutput>>,
}

impl AstCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CacheStore<(Blake3Hash, RepresentationMode), SkeletonOutput> for AstCache {
    #[inline]
    fn get(&self, key: &(Blake3Hash, RepresentationMode)) -> Option<Arc<SkeletonOutput>> {
        self.inner.get(key).map(|r| Arc::clone(r.value()))
    }

    #[inline]
    fn insert(&self, key: (Blake3Hash, RepresentationMode), value: Arc<SkeletonOutput>) {
        self.inner.insert(key, value);
    }

    #[inline]
    fn len(&self) -> usize {
        self.inner.len()
    }
}
