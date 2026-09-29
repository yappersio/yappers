//! The Space join preview through the active account network (test round
//! 1, T8; see `crate::scoped_room`'s `join_preview`): a previewer that dials
//! from the running endpoint, reads a code through the short-code registry
//! and keeps answers in the runtime's cache; and the signed Space name a
//! link this device shares carries.

use std::sync::Arc;

use hub_core::ids::RoomId;
use hub_net::{IrohScopedDialer, ScopedDialer};

use crate::{
    AccountNetworkSupervisor, AccountNetworkSupervisorError, SCOPED_INVITE_LINK_PREFIX,
    SCOPED_JOIN_LINK_PREFIX, ScopedJoinPreviewer, ScopedLinkDisplayHint,
};

impl AccountNetworkSupervisor {
    /// A previewer for `input` -- an invite link, a join link or a Space
    /// code -- over the running network, which the caller can await without
    /// holding this supervisor: a preview waits on a peer for up to seconds.
    /// Only a code reaches the short-code registry, whose first use also
    /// starts republishing this device's own codes.
    pub fn scoped_join_previewer(
        &mut self,
        input: &str,
    ) -> Result<ScopedJoinPreviewer, AccountNetworkSupervisorError> {
        let trimmed = input.trim();
        let is_link = trimmed.starts_with(SCOPED_INVITE_LINK_PREFIX)
            || trimmed.starts_with(SCOPED_JOIN_LINK_PREFIX);
        let registry = if is_link {
            None
        } else {
            self.short_code_registry().ok()
        };
        let runtime = self.active_runtime()?;
        let dialer: Arc<dyn ScopedDialer> =
            Arc::new(IrohScopedDialer::new(runtime.endpoint().clone()));
        let cache = runtime.join_preview_cache();
        Ok(ScopedJoinPreviewer::new(
            self.shared_app(),
            dialer,
            registry,
            cache,
        ))
    }

    /// The signed Space name a link to `room_id` this device shares carries
    /// (test round 1, T8). See
    /// [`crate::AccountNetworkRuntime::scoped_link_display_hint`].
    pub fn scoped_link_display_hint(
        &self,
        room_id: RoomId,
    ) -> Result<Option<ScopedLinkDisplayHint>, AccountNetworkSupervisorError> {
        Ok(self.active_runtime()?.scoped_link_display_hint(room_id))
    }
}
