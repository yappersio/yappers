//! Bounded outbox-owned authoring degradation; this marker grants no transport work.

use crate::{
    ids::{AccountId, DeliveryId},
    mailbox::mailbox_body,
};

mailbox_body! {
    /// Durable visible live-only outcome when optional mailbox metadata is full.
    ClientSendUnavailable, max=Self::STRUCTURAL_MAX_BYTES, ext=64, {
        /// Account owning the corresponding house outbox delivery.
        account: AccountId,
        /// Existing delivery identity, never a second outbox allocation.
        logical_id: DeliveryId,
        /// Existing immutable packet revision.
        revision: u32,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::{
        CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body,
    };
    #[test]
    fn visible_live_only_marker_retains_optional_fields_and_refuses_critical_semantics() {
        let marker = ClientSendUnavailable {
            account: AccountId::from_bytes([1; 32]),
            logical_id: DeliveryId::from_bytes([2; 16]),
            revision: 1,
            ext: Default::default(),
        };
        let mut future = encode_canonical_body(&marker).unwrap();
        future.extend_from_slice(&[3, 2, 1, 42]);
        let mut read: ClientSendUnavailable = decode_canonical_body(&future).unwrap();
        read.revision = 2;
        let rewritten = encode_canonical_body(&read).unwrap();
        assert!(rewritten.ends_with(&[3, 2, 1, 42]));
        let mut critical = encode_canonical_body(&marker).unwrap();
        critical.extend_from_slice(&[3, 3, 1, 42]);
        assert!(matches!(
            decode_canonical_body::<ClientSendUnavailable>(&critical),
            Err(CanonicalWireError::Unknown(_))
        ));
        assert_eq!(
            ClientSendUnavailable::MAX_BODY_BYTES,
            ClientSendUnavailable::STRUCTURAL_MAX_BYTES
        );
    }
}
