//! Shared immutable governance-closure source for manifest authority evidence.

use std::sync::Arc;

use crate::governance::RootGovernanceEnvelope;

pub trait ManifestAuthorityClosure: std::fmt::Debug + Send + Sync {
    fn len(&self) -> usize;
    fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug)]
pub struct ManifestAuthorityClosureSource {
    inner: Arc<dyn ManifestAuthorityClosure>,
}

#[derive(Debug)]
struct ArcClosure {
    envelopes: Arc<[RootGovernanceEnvelope]>,
}

pub struct ManifestAuthorityClosureIter<'a> {
    source: &'a ManifestAuthorityClosureSource,
    front: usize,
    back: usize,
}

impl ManifestAuthorityClosureSource {
    #[must_use]
    pub fn new(inner: Arc<dyn ManifestAuthorityClosure>) -> Self {
        Self { inner }
    }

    #[must_use]
    pub fn from_arc(envelopes: Arc<[RootGovernanceEnvelope]>) -> Self {
        Self::new(Arc::new(ArcClosure { envelopes }))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    #[must_use]
    pub fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope> {
        self.inner.envelope(index)
    }

    #[must_use]
    pub fn iter(&self) -> ManifestAuthorityClosureIter<'_> {
        ManifestAuthorityClosureIter {
            source: self,
            front: 0,
            back: self.len(),
        }
    }

    #[must_use]
    pub fn shares_source_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl ManifestAuthorityClosure for ArcClosure {
    fn len(&self) -> usize {
        self.envelopes.len()
    }

    fn envelope(&self, index: usize) -> Option<&RootGovernanceEnvelope> {
        self.envelopes.get(index)
    }
}

impl<'a> Iterator for ManifestAuthorityClosureIter<'a> {
    type Item = &'a RootGovernanceEnvelope;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        let envelope = self.source.envelope(self.front)?;
        self.front += 1;
        Some(envelope)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.back.saturating_sub(self.front);
        (remaining, Some(remaining))
    }
}

impl DoubleEndedIterator for ManifestAuthorityClosureIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        self.source.envelope(self.back)
    }
}

impl ExactSizeIterator for ManifestAuthorityClosureIter<'_> {}
