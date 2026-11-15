//! A governance record read off the wire (ADR 0055 plan slice S46m): its
//! header decoded from the operation's own body, with what a record cannot
//! state about itself restored (see `hub_core::room_scoped_governance`).

use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    ids::{ChainRef, RoomOperationId},
    room_scoped_control::RoomScopedControlKind,
    room_scoped_governance::{
        GovernanceRecord, RoomScopedChainRefIdBody, SubjectClock, SubjectKey, SubjectWrite,
        decode_governance_record, derive_room_scoped_chain_ref,
    },
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
    wire::WireVersion,
};

use super::{GovernanceInput, GovernanceRefusal};

/// The subject a record of `kind` founds under its own id, which its header
/// leaves out: an invite's, a role's and a join link's.
pub(super) fn own_subject(
    kind: RoomScopedControlKind,
    operation_id: RoomOperationId,
) -> Option<SubjectKey> {
    if kind == RoomScopedControlKind::TARGET_INVITE_CREATED {
        Some(SubjectKey::Invite(operation_id))
    } else if kind == RoomScopedControlKind::ROLE_DEFINED {
        Some(SubjectKey::Role(operation_id))
    } else if kind == RoomScopedControlKind::JOIN_LINK_CREATED {
        Some(SubjectKey::JoinLink(operation_id))
    } else {
        None
    }
}

/// The reference of the device chain `body` continues in its scope (ADR
/// 0055 plan slice S46j): a governance record's dot is this and its
/// `author_seq`. `None` when the body's scope or author do not derive one.
#[must_use]
pub fn governance_chain_ref(body: &RoomScopedOperationIdBody) -> Option<ChainRef> {
    derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: body.scope,
        account_id: body.author_account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    })
    .ok()
}

impl GovernanceInput {
    /// A GOVERNANCE operation as the evaluator takes it: the header its body
    /// carries, required since plan slice S46m, with what the record cannot
    /// state restored -- the genesis names itself as its authority, and an
    /// invite or a role writes the subject it founds under its own id, with
    /// no supersedes and its own dot for a clock.
    ///
    /// [`GovernanceRefusal::InvalidHeader`] for a body that does not decode
    /// as a governance record; a genesis naming an authority, or any other
    /// record naming none; and a header writing three subjects beside the
    /// one restored. [`GovernanceRefusal::Undecodable`] for a chain whose
    /// reference does not derive.
    pub fn from_operation(
        operation: Arc<SignedRoomScopedOperation>,
    ) -> Result<Self, GovernanceRefusal> {
        let record =
            decode_governance_record(&operation).map_err(|_| GovernanceRefusal::InvalidHeader)?;
        Self::from_record(operation, record)
    }

    /// [`Self::from_operation`] with the operation's body already decoded, so
    /// a reader that decoded it for its own checks decodes it once.
    pub fn from_record(
        operation: Arc<SignedRoomScopedOperation>,
        record: GovernanceRecord,
    ) -> Result<Self, GovernanceRefusal> {
        let mut header = record.header;
        let kind = record.action.kind;
        let operation_id = operation.unsigned.operation_id;
        let genesis = kind == RoomScopedControlKind::SPACE_CREATED;
        if genesis != header.authority.is_empty() {
            return Err(GovernanceRefusal::InvalidHeader);
        }
        if genesis {
            header.authority = BoundedVec::new(vec![operation_id])
                .map_err(|_| GovernanceRefusal::InvalidHeader)?;
        }
        if let Some(subject) = own_subject(kind, operation_id) {
            let body = &operation.unsigned.id_body;
            let chain = governance_chain_ref(body).ok_or(GovernanceRefusal::Undecodable)?;
            let clock = SubjectClock {
                entries: BoundedVec::new(vec![(chain, body.author_seq)])
                    .map_err(|_| GovernanceRefusal::InvalidHeader)?,
                truncated: false,
            };
            let mut writes = header.writes.into_inner();
            writes.push(SubjectWrite {
                subject,
                supersedes: BoundedVec::new(Vec::new())
                    .map_err(|_| GovernanceRefusal::InvalidHeader)?,
                clock,
            });
            header.writes =
                BoundedVec::new(writes).map_err(|_| GovernanceRefusal::InvalidHeader)?;
        }
        Ok(Self { operation, header })
    }
}
