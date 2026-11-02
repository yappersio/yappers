//! Opaque bounded range continuation also escapes malformed oversized-key subtrees.

use super::{MailboxError, MailboxResult};

/// Repository-created continuation. Callers return it only to the same scan family.
/// It is a transient range position, not a transport message or durable account record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxScanCursor {
    /// Repository-owned encoded range boundary.
    pub(super) key: Vec<u8>,
    /// Oversized-key escape may include the computed successor boundary.
    pub(super) inclusive: bool,
    /// Only the producing scan family can consume this hint.
    pub(super) scope: u8,
}

impl MailboxScanCursor {
    /// Whether this continuation advances beyond an earlier position in the same query.
    pub fn advances(&self, previous: &Self) -> bool {
        self.scope == previous.scope
            && (self.key > previous.key
                || self.key == previous.key && previous.inclusive && !self.inclusive)
    }

    pub(crate) fn validate(&self, prefix: &[u8], maximum: usize, scope: u8) -> MailboxResult<()> {
        if self.scope != scope || !self.key.starts_with(prefix) || self.key.len() > maximum {
            return Err(MailboxError::InvalidInput("mailbox scan cursor scope"));
        }
        Ok(())
    }
    pub(crate) fn key(&self) -> &[u8] {
        &self.key
    }
    pub(crate) fn includes(&self, key: &[u8]) -> bool {
        if self.inclusive {
            key >= self.key.as_slice()
        } else {
            key > self.key.as_slice()
        }
    }

    pub(crate) fn after(key: &[u8], prefix_len: usize, maximum: usize, scope: u8) -> Option<Self> {
        if key.len() <= maximum {
            return Some(Self {
                key: key.to_vec(),
                inclusive: false,
                scope,
            });
        }
        let mut next = key.get(..maximum)?.to_vec();
        for index in (prefix_len..maximum).rev() {
            let byte = next.get_mut(index)?;
            if *byte < u8::MAX {
                *byte += 1;
                for rest in next.get_mut(index + 1..)? {
                    *rest = 0;
                }
                return Some(Self {
                    key: next,
                    inclusive: true,
                    scope,
                });
            }
        }
        None
    }
}
