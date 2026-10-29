//! Durable foreground authority allowances; these local rows grant no remote authority.
use crate::{codec::CanonicalBody, ids::AccountId, mailbox::mailbox_body};

/// Full current RecordGet response allowance including envelope headroom and Hub frame header.
pub const RECORD_REPLY_WIRE_BYTES: usize = crate::mailbox::replies::RecordGetReply::MAX_BODY_BYTES
    + crate::mailbox::ops::MailboxFrame::MAX_EXTENSION_BYTES
    + 3
    + 16
    + 3
    + crate::frame::FRAME_HEADER_LEN;
/// Maximum intact canonical envelope body retained for an unsupported record response.
pub const RECORD_REPLY_BODY_BYTES: usize = RECORD_REPLY_WIRE_BYTES - crate::frame::FRAME_HEADER_LEN;

mailbox_body! {
    /// Exact unsupported record response scoped independently from inbox fetch evidence.
    ClientAcquisitionEvidence,max=262644,ext=64,{
        /// Local staging owner.
        account:AccountId,
        /// Account whose record was being requested; raw response grants no authority.
        peer:AccountId,
        /// Pinned connected service supplying the frame.
        store:crate::mailbox::ids::StoreId,
        /// Expected recovery or authority family from the outstanding request.
        kind:crate::mailbox::records::RecordKind,
        /// Expected pinned record, or None for latest.
        record_id:Option<[u8;32]>,
        /// Requested page index, independent of any untrusted response claim.
        page_index:u32,
        /// Exact canonical MailboxFrame retaining all unknown payload and envelope fields.
        frame:crate::bounded::BoundedBytes<RECORD_REPLY_BODY_BYTES>,
        /// Interpreter level at this bounded attempt.
        format_level:u32,
        /// Corrected first observation time.
        observed_at_ms:u64,
        /// Separate explicit retry identity; None is automatic work.
        retry:Option<[u8;16]>,
    }
}

mailbox_body! {
    /// Per-contact automatic, global automatic, or explicit-job acquisition usage.
    ClientAcquisitionBudget,max=221,ext=64,{
        /// Local account; absent only for the shared automatic global allowance.
        account:Option<AccountId>,
        /// Remote account; absent together with account for the global allowance.
        peer:Option<AccountId>,
        /// Explicit user retry identity, separate from automatic daily usage.
        retry:Option<[u8;16]>,
        /// Corrected UTC day of automatic usage; never rolled backwards.
        day:u64,
        /// Reserved or consumed complete response wire bytes, including frame overhead.
        bytes:u64,
        /// Last requested new authority revision for this contact.
        last_revision:Option<u64>,
        /// Exact plaintext snapshot identity paired with the revision for throttling only.
        last_plaintext_hash:Option<[u8;32]>,
        /// Corrected time when that new revision was admitted.
        last_revision_at_ms:u64,
    }; validate=|row:&ClientAcquisitionBudget| {
        if row.account.is_some()!=row.peer.is_some()
            || (row.retry.is_some() && row.account.is_none())
            || row.retry==Some([0;16]) {
            return Err(crate::codec::CanonicalShapeError::new("acquisition budget scope"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::{CanonicalBody, decode_canonical_body, encode_canonical_body};

    #[test]
    fn maximum_and_e64_preserve_acquisition_budget_fields() {
        assert_eq!(
            ClientAcquisitionBudget::MAX_BODY_BYTES,
            ClientAcquisitionBudget::STRUCTURAL_MAX_BYTES
        );
        let mut row = ClientAcquisitionBudget {
            account: Some(AccountId::from_bytes([1; 32])),
            peer: Some(AccountId::from_bytes([2; 32])),
            retry: Some([3; 16]),
            day: u64::MAX,
            bytes: u64::MAX,
            last_revision: Some(u64::MAX),
            last_plaintext_hash: Some([4; 32]),
            last_revision_at_ms: u64::MAX,
            ext: Default::default(),
        };
        row.ext.unknown.push(2, vec![7; 61]);
        let maximum = encode_canonical_body(&row).unwrap();
        assert_eq!(maximum.len(), ClientAcquisitionBudget::MAX_BODY_BYTES);
        assert!(decode_canonical_body::<ClientAcquisitionBudget>(&maximum).unwrap() == row);
        row.ext = Default::default();
        let mut bytes = encode_canonical_body(&row).unwrap();
        bytes.extend_from_slice(&[3, 2, 1, 7]);
        let mut decoded: ClientAcquisitionBudget = decode_canonical_body(&bytes).unwrap();
        decoded.bytes = 1;
        let next = encode_canonical_body(&decoded).unwrap();
        assert!(next.ends_with(&[3, 2, 1, 7]));
        bytes.truncate(bytes.len() - 4);
        bytes.extend_from_slice(&[3, 3, 1, 7]);
        assert!(matches!(
            decode_canonical_body::<ClientAcquisitionBudget>(&bytes),
            Err(crate::codec::CanonicalWireError::Unknown(_))
        ));
    }
    #[test]
    fn exact_unknown_record_envelope_has_a_reserved_bounded_local_home() {
        assert_eq!(RECORD_REPLY_WIRE_BYTES, 262440);
        assert_eq!(
            ClientAcquisitionEvidence::STRUCTURAL_MAX_BYTES,
            ClientAcquisitionEvidence::MAX_BODY_BYTES
        );
        let mut ext = crate::codec::OpaqueExtensions::empty();
        ext.unknown.push(2, vec![8; 61]);
        let row = ClientAcquisitionEvidence {
            account: AccountId::from_bytes([1; 32]),
            peer: AccountId::from_bytes([2; 32]),
            store: crate::mailbox::ids::StoreId::from_bytes([3; 16]),
            kind: crate::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
            record_id: Some([4; 32]),
            page_index: u32::MAX,
            frame: crate::bounded::BoundedBytes::new(vec![5; RECORD_REPLY_BODY_BYTES]).unwrap(),
            format_level: u32::MAX,
            observed_at_ms: u64::MAX,
            retry: Some([6; 16]),
            ext,
        };
        let bytes = encode_canonical_body(&row).unwrap();
        assert_eq!(bytes.len() + 2, ClientAcquisitionEvidence::MAX_BODY_BYTES);
        assert!(decode_canonical_body::<ClientAcquisitionEvidence>(&bytes).unwrap() == row);
    }
}
