//! Local progress hints for the existing authenticated account DeviceSync carrier.

use crate::{
    ids::{AccountId, DeviceId},
    mailbox::mailbox_body,
};

crate::codec::extensions! {
    /// Independent fair scheduling hints for kind 6; neither grants account or service authority.
    pub struct ClientSyncProgressExtensions {
        /// Next cyclic position in the bounded deterministic proposal order.
        2 => next_slot_proposal: u32,
        /// Alternates the first mailbox work class when a small session cannot fit both.
        4 => prefer_slot_proposals: bool,
        /// Exact fully staged transfer waiting for local pins or supported semantics.
        6 => completed_transfer: [u8;32],
    }
}

mailbox_body! {
    /// A cyclic sender cursor and exact completed receive identity, never account authority.
    ClientSyncProgress, max = 197, ext = 64, ext_type = ClientSyncProgressExtensions, {
        /// Authenticated own account.
        account: AccountId,
        /// Authenticated sibling, independently scoped from other transfers.
        peer: DeviceId,
        /// Last fully verified and atomically installed incoming state digest.
        installed_state: [u8;32],
        /// Complete unsupported state retained without policy effects.
        unsupported_state: [u8;32],
        /// Last reader that attempted the retained unsupported state.
        format_level: u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{CanonicalBody, decode_canonical_body, encode_canonical_body};

    #[test]
    fn frozen_source_reserves_its_full_state_and_extension_boundary() {
        assert_eq!(
            ClientSyncSource::STRUCTURAL_MAX_BYTES,
            ClientSyncSource::MAX_BODY_BYTES
        );
    }

    #[test]
    fn bounded_progress_keeps_ignorable_fields_on_rewrite()
    -> Result<(), crate::codec::CanonicalWireError> {
        assert_eq!(
            ClientSyncProgress::STRUCTURAL_MAX_BYTES,
            ClientSyncProgress::MAX_BODY_BYTES
        );
        let mut row = ClientSyncProgress {
            account: AccountId::from_bytes([1; 32]),
            peer: DeviceId::from_bytes([2; 32]),
            installed_state: [4; 32],
            unsupported_state: [5; 32],
            format_level: u32::MAX,
            ext: Default::default(),
        };
        row.ext.unknown.push(8, vec![8; 8]);
        let bytes = encode_canonical_body(&row)?;
        let mut decoded: ClientSyncProgress = decode_canonical_body(&bytes)?;
        decoded.installed_state = [9; 32];
        assert_eq!(decoded.ext, row.ext);
        assert_eq!(
            decode_canonical_body::<ClientSyncProgress>(&encode_canonical_body(&decoded)?)?.ext,
            row.ext
        );
        Ok(())
    }
}

mailbox_body! {
    /// One coherent private state remains frozen through bounded clean account sessions.
    ClientSyncSource, max=55311592, ext=64, {
        /// Authenticated local account whose state is captured.
        account: AccountId,
        /// Current own device receiving this transfer.
        peer: DeviceId,
        /// Opaque transfer identity; a different chunk layout gets a fresh identity.
        state_id: [u8;32],
        /// Exact full-state BLAKE3 digest, independent of the chunk layout.
        digest: [u8;32],
        /// Frozen chunk size negotiated by the current session.
        page_bytes: u32,
        /// Next page after contiguous clean-session completion.
        next_page: u32,
        /// Exact current-family state; never a root signing seed.
        state: crate::codec::CanonicalBytes<crate::mailbox::sync_types::MailboxSyncState,55311386>,
    }; validate = validate_source
}

fn validate_source(row: &ClientSyncSource) -> Result<(), crate::codec::CanonicalShapeError> {
    if row.page_bytes == 0
        || row.page_bytes > 240000
        || row.state_id == [0; 32]
        || row.next_page as usize >= row.state.as_bytes().len().div_ceil(row.page_bytes as usize)
    {
        return Err(crate::codec::CanonicalShapeError::new(
            "invalid frozen sync source layout",
        ));
    }
    Ok(())
}
