//! Exact contact capability and first-contact intent persistence with canonical E64.

use crate::{
    codec::CanonicalBytes,
    ids::AccountId,
    mailbox::{
        authority::AuthorityLocator,
        mailbox_body,
        ticket::{ContactTicket, DeviceCertificate},
    },
};
crate::wire::open_u16_registry!(
    /// Local capability state; unknown decisions grant no rights.
    ClientTicketStatus { CURRENT=0, NEEDS_REFRESH=1, REVOKED=2 }
);
impl crate::codec::ValidateField for ClientTicketStatus {}
impl crate::mailbox::limits::WireMaximum for ClientTicketStatus {
    const MAX: usize = 3;
}
mailbox_body! {
    /// Exact issuer-signed ticket installed only after latest complete authority validation.
    ClientTicketRow,max=2893,ext=512,ext_type=crate::mailbox::request::TicketExchangeExtensions,{
        /// Local intended contact.
        account:AccountId,
        /// Account that issued the capability.
        peer:AccountId,
        /// Exact signed one/two-store capability.
        ticket:CanonicalBytes<ContactTicket,584>,
        /// Exact latest authority locator supplied by the validated control carrier.
        authority:CanonicalBytes<AuthorityLocator,1419>,
        /// Carried root certificate, or absent for a recovered ticket verified against latest complete governance.
        certificate:Option<CanonicalBytes<DeviceCertificate,262>>,
        /// Authority union under which installation was accepted.
        authority_fingerprint:[u8;32],
        /// Local CAS revision, not signed policy precedence.
        revision:u64,
        /// Current, refresh-required or locally revoked.
        state:ClientTicketStatus,
    };validate=|row:&ClientTicketRow| {
        if !row.state.is_known() {return Err(crate::codec::CanonicalShapeError::unknown(row.state.code()));}
        Ok(())
    }
}

crate::wire::open_u16_registry!(
    /// First-contact or ticket control awaiting latest authority outside the wake budget.
    ClientControlKind { REQUEST=0, TICKET_EXCHANGE=1 }
);
crate::wire::open_u16_registry!(
    /// Durable control validation lifecycle; staging alone grants no permission or ACK.
    ClientControlState { STAGED=0, VERIFIED=1, UNSUPPORTED=2, REJECTED=3 }
);
impl crate::codec::ValidateField for ClientControlKind {}
impl crate::codec::ValidateField for ClientControlState {}
impl crate::mailbox::limits::WireMaximum for ClientControlKind {
    const MAX: usize = 3;
}
impl crate::mailbox::limits::WireMaximum for ClientControlState {
    const MAX: usize = 3;
}
mailbox_body! {
    /// Encrypted copy and locally opened control evidence retained before authority retrieval.
    ClientControlJob,max=283151,ext=64,{
        /// Local intended recipient.
        account:AccountId,
        /// Source service whose copy remains pending until verification.
        store:crate::mailbox::ids::StoreId,
        /// Exact source copy identity.
        copy_id:crate::mailbox::ids::CopyId,
        /// Exact authenticated outer encrypted copy.
        copy:CanonicalBytes<crate::mailbox::copy::Copy,278762>,
        /// Typed control family.
        kind:ClientControlKind,
        /// Exact canonical request or exchange bytes, not a projected signed object.
        body:crate::bounded::BoundedBytes<4096>,
        /// Root-certificate-authenticated claimed sender; active membership remains pending.
        peer:AccountId,
        /// Exact local commitment to the authenticated control category and body.
        identity:[u8;32],
        /// Original frozen transport deadline.
        not_after:u64,
        /// Earliest bounded offline retry.
        retry_at_ms:u64,
        /// Staged, verified, unsupported or rejected.
        state:ClientControlState,
        /// Last house format attempted.
        format_level:u32,
        /// Accepted complete authority commitment after verification; zero while staged.
        authority_fingerprint:[u8;32],
        /// Exact encrypted authority acquisition to resume outside notification wakes.
        authority_job:Option<[u8;16]>,
    };validate=|row:&ClientControlJob| {
        if !row.kind.is_known() {return Err(crate::codec::CanonicalShapeError::unknown(row.kind.code()));}
        if !row.state.is_known() {return Err(crate::codec::CanonicalShapeError::unknown(row.state.code()));}
        Ok(())
    }
}

crate::codec::extensions! {
    /// Local admission results, independent of the exact signed control body.
    pub struct ClientControlSemanticExtensions {
        /// A final no-effect request rejection, always accompanied by handled.
        4 => rejected: bool,
        /// Deferred admission waits until local authority/frontier/window inputs change.
        6 => deferred_inputs: [u8;32],
    }
}
mailbox_body! {
    /// One authenticated semantic control per sender and logical request/exchange identity.
    ClientControlSemanticRow,max=4288,ext=64,ext_type=ClientControlSemanticExtensions,{
        /// Local account holding the control.
        account:AccountId,
        /// Signed sender identity.
        peer:AccountId,
        /// Exact request or ticket-exchange family.
        kind:ClientControlKind,
        /// Signed request_id or exchange logical_id; never a synthetic packet identifier.
        logical:[u8;16],
        /// Exact signed control body retained for the existing contact UI and first reply.
        body:crate::bounded::BoundedBytes<4096>,
        /// Exact control-body commitment shared by every authenticated store/epoch copy.
        identity:[u8;32],
        /// Frozen original transport deadline.
        not_after:u64,
        /// Existing contact flow has consumed this logical event exactly once.
        handled:bool,
    };validate=|row:&ClientControlSemanticRow| {
        if !row.kind.is_known() {return Err(crate::codec::CanonicalShapeError::unknown(row.kind.code()));}
        if row.ext.rejected == Some(true) && (!row.handled || row.kind != ClientControlKind::REQUEST) {
            return Err(crate::codec::CanonicalShapeError::new("rejection requires a handled request"));
        }
        if row.ext.deferred_inputs.is_some() && (row.handled || row.kind != ClientControlKind::REQUEST) {
            return Err(crate::codec::CanonicalShapeError::new("deferred inputs require an unhandled request"));
        }
        Ok(())
    }
}
mailbox_body! {
    /// Disposable bounded scan position, preserving forward fields during fair offline work.
    ClientControlCursor,max=179,ext=64,{
        /// Local account scanned.
        account:AccountId,
        /// Last key or next valid fixed-key prefix after a malformed long key.
        after:Option<crate::bounded::BoundedBytes<80>>,
        /// Includes the stored prefix when skipping an impossible long-key branch.
        inclusive:bool,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::CanonicalBody;
    #[test]
    fn full_extension_structural_maxima_are_exact() {
        assert_eq!(
            ClientTicketRow::STRUCTURAL_MAX_BYTES,
            ClientTicketRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientControlJob::STRUCTURAL_MAX_BYTES,
            ClientControlJob::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientControlSemanticRow::STRUCTURAL_MAX_BYTES,
            ClientControlSemanticRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientControlCursor::STRUCTURAL_MAX_BYTES,
            ClientControlCursor::MAX_BODY_BYTES
        );
    }
}

#[cfg(test)]
mod forward_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::mailbox::storage_types::client_control::forward_tests::{
        certificate, forward, locator, ticket,
    };
    #[test]
    fn future_ticket_fields_survive_reconciliation_without_new_permission() {
        forward(
            ClientTicketRow {
                account: AccountId::from_bytes([1; 32]),
                peer: AccountId::from_bytes([2; 32]),
                ticket: ticket(),
                authority: locator(),
                certificate: Some(certificate()),
                authority_fingerprint: [3; 32],
                revision: 1,
                state: ClientTicketStatus::CURRENT,
                ext: Default::default(),
            },
            |r| r.revision += 1,
        );
        let copy = crate::mailbox::operation_tests::copy(0);
        let header = copy.header.decode().unwrap();
        forward(
            ClientControlJob {
                account: AccountId::from_bytes([1; 32]),
                store: crate::mailbox::ids::StoreId::from_bytes([2; 16]),
                copy_id: header.copy_id,
                copy: CanonicalBytes::from_value(&copy).unwrap(),
                kind: ClientControlKind::REQUEST,
                body: crate::bounded::BoundedBytes::new(vec![1]).unwrap(),
                peer: AccountId::from_bytes([3; 32]),
                identity: [4; 32],
                not_after: 10,
                retry_at_ms: 0,
                state: ClientControlState::STAGED,
                format_level: 1,
                authority_fingerprint: [0; 32],
                authority_job: None,
                ext: Default::default(),
            },
            |r| r.retry_at_ms += 1,
        );
        forward(
            ClientControlCursor {
                account: AccountId::from_bytes([1; 32]),
                after: None,
                inclusive: false,
                ext: Default::default(),
            },
            |r| r.inclusive = true,
        );
        forward(
            ClientControlSemanticRow {
                account: AccountId::from_bytes([1; 32]),
                peer: AccountId::from_bytes([2; 32]),
                kind: ClientControlKind::REQUEST,
                logical: [3; 16],
                body: crate::bounded::BoundedBytes::new(vec![1]).unwrap(),
                identity: [4; 32],
                not_after: 10,
                handled: false,
                ext: Default::default(),
            },
            |r| r.handled = true,
        );
    }
}
