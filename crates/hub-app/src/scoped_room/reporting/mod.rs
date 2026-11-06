//! Moderator-only report delivery over authenticated Space sessions, never gossip.
use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, sync::WriterQueue};
use crate::{HubApp, StateInvalidationScope};
use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomScopeId},
    reporting::*,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, GovernanceView};
use hub_store::reporting::{Ingress, MAX_ROOM_ENTRIES};

use std::sync::{Arc, Mutex, PoisonError};

mod admission;
mod authority;
mod budget;
mod incoming;
mod lifecycle;
mod maintenance;
mod queries;
mod session;
pub(in crate::scoped_room) mod transport;
mod use_cases;

pub use authority::is_report_moderator;
use authority::{key_at, moderator_at, recipient, required, verified};
use incoming::Incoming;
use lifecycle::invalidate_reports;
pub(super) use lifecycle::permissions_changed;
pub(super) use maintenance::Maintenance;
pub use queries::{REPORT_PAGE_SIZE, ReportCursor};
pub(super) use session::{received, session_changed};

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error(transparent)]
    Room(Box<ScopedRoomError>),
    #[error(transparent)]
    Store(#[from] hub_store::reporting::ReportStoreError),
    #[error(transparent)]
    Codec(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error("report access denied")]
    Denied,
    /// #49 (owner decision): the owner, Admins and moderators -- anyone
    /// holding report moderation -- cannot be reported as members; abuse by
    /// a Space's own staff goes through a report of the Space.
    #[error("staff cannot be reported")]
    TargetIsStaff,
    #[error("no wall clock")]
    Clock,
}
impl From<ScopedRoomError> for ReportError {
    fn from(error: ScopedRoomError) -> Self {
        Self::Room(Box::new(error))
    }
}
pub struct ScopedReport {
    pub report_id: ReportId,
    pub meta: ReportMeta,
    pub statement: Option<ReportStatement>,
}
pub struct ScopedReportsPage {
    pub rows: Vec<ScopedReport>,
    pub next: Option<ReportCursor>,
}

fn room_context(
    uc: &ScopedRoomUseCases,
    room: RoomId,
) -> Result<(AccountId, Arc<GovernanceState>), ReportError> {
    Ok((uc.local_account_id()?, governance::state(&uc.app, room)?))
}
fn topic(room: RoomId) -> Result<RoomScopeId, ReportError> {
    Ok(derive_room_scope_id(&authoring::space_scope(room))?)
}
fn now() -> Result<u64, ReportError> {
    super::voice_presence::presence_now_ms().ok_or(ReportError::Clock)
}
#[cfg(test)]
mod tests;
