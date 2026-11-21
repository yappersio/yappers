//! Space read markers (ADR 0055 plan slice S7a): the use-case layer S7b's desktop routing
//! needs to mark a channel read and to read that marker back, on top of the durable table
//! [`hub_store::Store::room_scoped_read_marker`]/
//! [`hub_store::Store::advance_room_scoped_read_marker`] hold.
//!
//! **Read state syncs across the account's own devices** (owner decision 2026-11-21, as in
//! comparable apps' linked devices). A marker move here sets the sibling wake runtime's
//! `reads_dirty` flag; it signs the newest position per channel into one account-private
//! read record (`SiblingWakeReads`), at most one per two seconds, which own-account sync
//! carries to every active sibling and nothing else. A sibling adopts it through
//! [`adopt_sibling_reads`]: max under G9 order, so an older position never
//! un-reads. Each device also derives a local read position when it admits a verified message
//! written by its own account, including a sibling device's.
//!
//! A local mark never trusts a caller-supplied position directly: it
//! resolves its own position from admitted local state
//! ([`super::projection::ScopedRoomUseCases::channel_message_cursor`])
//! rather than accepting one, so a marker for a message the
//! local store does not hold is the typed
//! [`ScopedReadMarkerError::MessageNotFound`] refusal, never a row the
//! durable table is asked to accept blindly. The one position taken as given
//! is a sibling's, from a record this account's own device signed: it may name
//! a message this device has not caught up to yet, which then arrives read.

use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use hub_store::{RoomScopedReadMarkerError, RoomScopedReadMarkerPosition, RoomScopedRoomOrigin};

use super::{ScopedMessageCursor, ScopedRoomError, ScopedRoomUseCases, governance, index};
use crate::StateInvalidationScope;

/// Typed errors for [`ScopedRoomUseCases::mark_channel_read`] and
/// [`ScopedRoomUseCases::channel_read_marker`]. Mirrors
/// [`super::projection::ScopedProjectionError`]'s own shape: `Room` covers
/// every store/authorization failure this module's two methods can hit
/// (chiefly [`ScopedRoomError::NoChannelAccess`]), `Store` covers a fault
/// from the durable marker table itself, and [`Self::MessageNotFound`] is
/// this module's own one addition -- marking read past a message the local
/// store does not hold at all is a typed refusal, never a silent write of
/// some other position.
#[derive(Debug, thiserror::Error)]
pub enum ScopedReadMarkerError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Store(#[from] RoomScopedReadMarkerError),
    #[error(
        "room {room_id:?} channel {channel_id:?} has no locally admitted message {operation_id:?}"
    )]
    MessageNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    },
}

impl ScopedRoomUseCases {
    /// Marks `channel_id` read up to (and including) the message created by
    /// `operation_id` -- a [`super::ScopedMessageView::create_operation_id`]
    /// the caller already has in hand from [`Self::messages`]. Returns the
    /// marker's resulting position, which is `operation_id`'s own cursor
    /// only if this call actually advanced the marker (see below).
    ///
    /// Requires the local account to currently hold channel access, exactly
    /// [`Self::messages`]'s own gate. Fails with
    /// [`ScopedReadMarkerError::MessageNotFound`] if no admitted `MESSAGE`
    /// operation with this id exists in this channel locally -- a stale or
    /// foreign id, or one this device has simply not caught up to yet --
    /// resolved via [`Self::channel_message_cursor`], which never touches
    /// content or key material, so marking read never depends on being able
    /// to decrypt anything.
    ///
    /// Idempotent and monotonic: marking the same or an older message than
    /// the current marker succeeds and simply leaves the marker where it is
    /// ([`hub_store::Store::advance_room_scoped_read_marker`] takes the max
    /// under G9 order), so a caller need not itself track whether a mark
    /// would move the marker backwards before calling this.
    pub fn mark_channel_read(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    ) -> Result<ScopedMessageCursor, ScopedReadMarkerError> {
        self.mark_channel_read_with_before_write(room_id, channel_id, operation_id, || {})
    }

    /// Per-call interleaving seam; normal reads pass an empty closure.
    pub(super) fn mark_channel_read_with_before_write(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
        before_write: impl FnOnce(),
    ) -> Result<ScopedMessageCursor, ScopedReadMarkerError> {
        let local_account_id = self.local_account_id()?;
        let mut before_write = Some(before_write);
        for _ in 0..2 {
            let evidence_revision =
                match super::space_directory::read_hint_admission(&self.app, room_id) {
                    super::space_directory::ReadHintAdmission::Current(revision) => revision,
                    super::space_directory::ReadHintAdmission::Departed => {
                        return Err(ScopedRoomError::NoChannelAccess {
                            room_id,
                            channel_id,
                            account_id: local_account_id,
                        }
                        .into());
                    }
                    super::space_directory::ReadHintAdmission::Deferred => {
                        if let Some(before_write) = before_write.take() {
                            before_write();
                        }
                        continue;
                    }
                };
            let store = self.app.store();
            let state = governance::state(&self.app, room_id)?;
            if state
                .channel_lane_basis(channel_id, local_account_id)
                .is_none()
            {
                return Err(ScopedRoomError::NoChannelAccess {
                    room_id,
                    channel_id,
                    account_id: local_account_id,
                }
                .into());
            }

            let Some(cursor) = self.channel_message_cursor(room_id, channel_id, operation_id)?
            else {
                return Err(ScopedReadMarkerError::MessageNotFound {
                    room_id,
                    channel_id,
                    operation_id,
                });
            };
            let candidate =
                RoomScopedReadMarkerPosition::new(cursor.created_at_ms(), cursor.operation_id());
            // ADR 0055 plan slice S18: capture the position this device held
            // *before* advancing it. This table's own
            // `advance_room_scoped_read_marker` returns only the winning
            // position, never an outcome enum (see that method's own doc), so
            // whether this call actually moved the marker is reconstructed here
            // from a read taken just before the write.
            let previous = store.room_scoped_read_marker(local_account_id, room_id, channel_id)?;
            let (late_start, late_end) =
                hub_store::late_unread_range(local_account_id, room_id, channel_id);
            let had_late = !store
                .room_scoped_index_range(
                    hub_store::RoomScopedIndexTable::LateUnread,
                    &late_start,
                    &late_end,
                    1,
                )
                .map_err(ScopedRoomError::from)?
                .is_empty();
            if let Some(before_write) = before_write.take() {
                before_write();
            }
            // ADR 0055 plan slice S46e (design section 3.7, M8): every late
            // arrival recorded before now sorts at or before the marker's new
            // position, so the same guarded write clears all of them (C3-03):
            // an evidence change defers the read as a whole, never the clear
            // alone behind a read reported done.
            let Some(selected) = store.mark_room_scoped_channel_read_if_evidence_current(
                local_account_id,
                room_id,
                channel_id,
                candidate,
                evidence_revision,
            )?
            else {
                continue;
            };
            // A re-mark can clear late arrivals without moving the position. The per-channel
            // summary must be dropped in that case as well; mention-query semantics stay intact.
            self.app.scoped_room_runtime.invalidate_dashboard(&[
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ]);
            if previous != Some(selected) || had_late {
                self.app.sibling_wake.read_changed();
                // MC3 F1-c: the Space list only, for whatever sums a Space's
                // unread state. The marker is this device's own, and the count
                // it changes -- this channel's unread count in the channel list,
                // and the Space totals built from it -- is updated by the caller
                // that marked it, from this call's result, as the desktop
                // frontend does. Naming the channel or the Space too would make
                // every reader refetch the channel's messages and the Space's
                // members, roles and moderation, none of which the marker moves,
                // after every message it reads. Never published for a call that
                // leaves the marker exactly where it was (an older or
                // already-seen `candidate`, per this table's own idempotence) --
                // re-marking an already-read message must stay silent, not
                // re-invalidate on every replay.
                let _ = self.app.publish_state_invalidation(
                    local_account_id,
                    [
                        StateInvalidationScope::SpaceList,
                        StateInvalidationScope::SpaceDashboard { room_id },
                    ],
                );
                tracing::info!(
                    target: "hub_latency",
                    channel = %crate::latency_trace::Short(channel_id.as_bytes()),
                    op = %crate::latency_trace::Short(operation_id.as_bytes()),
                    "mark.read"
                );
            }
            return Ok(ScopedMessageCursor::new(
                selected.created_at_ms,
                selected.operation_id,
            ));
        }
        Err(ScopedRoomError::ActionAdmissionUnavailable.into())
    }

    /// #217: "Mark all as read" for a whole Space. Marks every channel of `room_id` the local
    /// account can access read through its newest locally held message, in one store write
    /// (which also clears each channel's late arrivals, as [`Self::mark_channel_read`] does).
    /// The unread and mention counts and the Space totals derive from these markers, so they
    /// fall to zero with it. One sibling read-receipt publication covers every channel moved.
    ///
    /// Costs a point read and a one-row reverse range read per channel; nothing per member.
    /// Returns each channel marked and its resulting marker; a channel with no held message
    /// is left out.
    pub fn mark_space_read(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<(RoomChannelId, ScopedMessageCursor)>, ScopedReadMarkerError> {
        let local_account_id = self.local_account_id()?;
        for _ in 0..2 {
            let evidence_revision =
                match super::space_directory::read_hint_admission(&self.app, room_id) {
                    super::space_directory::ReadHintAdmission::Current(revision) => revision,
                    super::space_directory::ReadHintAdmission::Departed => {
                        return Err(ScopedRoomError::NotSpaceMember {
                            room_id,
                            account_id: local_account_id,
                        }
                        .into());
                    }
                    super::space_directory::ReadHintAdmission::Deferred => continue,
                };
            let state = governance::state(&self.app, room_id)?;
            if !state.is_member(local_account_id) {
                return Err(ScopedRoomError::NotSpaceMember {
                    room_id,
                    account_id: local_account_id,
                }
                .into());
            }
            self.settle_permissions(room_id, index::PermissionTarget::All)?;
            index::ensure_index_ready(&self.app, room_id)?;
            let store = self.app.store();
            let mut marks = Vec::new();
            for (channel_id, _) in state.channels() {
                if state
                    .channel_lane_basis(channel_id, local_account_id)
                    .is_none()
                {
                    continue;
                }
                if let Some((created_at_ms, operation_id)) =
                    index::newest_listed(store, room_id, channel_id, u64::MAX)?
                {
                    marks.push((
                        channel_id,
                        RoomScopedReadMarkerPosition::new(created_at_ms, operation_id),
                    ));
                }
            }
            let Some(reads) = store.mark_room_scoped_channels_read_if_evidence_current(
                local_account_id,
                room_id,
                &marks,
                evidence_revision,
            )?
            else {
                continue;
            };
            self.app.scoped_room_runtime.invalidate_dashboard(
                &reads
                    .iter()
                    .map(|read| StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id: read.channel_id,
                    })
                    .collect::<Vec<_>>(),
            );
            if reads.iter().any(|read| read.moved) {
                // One flag for the whole Space: the sibling runtime signs one read chunk
                // with every moved channel's newest position.
                self.app.sibling_wake.read_changed();
                // As for one channel (see `mark_channel_read_with_before_write`): the
                // caller updates its channel counts from this result.
                let _ = self.app.publish_state_invalidation(
                    local_account_id,
                    [
                        StateInvalidationScope::SpaceList,
                        StateInvalidationScope::SpaceDashboard { room_id },
                    ],
                );
            }
            return Ok(reads
                .into_iter()
                .map(|read| {
                    (
                        read.channel_id,
                        ScopedMessageCursor::new(
                            read.position.created_at_ms,
                            read.position.operation_id,
                        ),
                    )
                })
                .collect());
        }
        Err(ScopedRoomError::ActionAdmissionUnavailable.into())
    }

    /// The local account's current read marker for `channel_id`, or `None`
    /// if this device has never marked anything read there.
    ///
    /// Does not itself require channel access: a marker set while access
    /// was held simply keeps reading back afterwards, the same way every
    /// other durable row in this crate separates "does the data exist
    /// locally" from "may this account act on it right now". Losing channel
    /// access alone does not clear it. Owner-approved LM-18 cleanup clears
    /// positions after a proven account-directory LEFT-only departure;
    /// retained own history must not reconstruct them while it stands.
    pub fn channel_read_marker(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Option<ScopedMessageCursor>, ScopedReadMarkerError> {
        let local_account_id = self.local_account_id()?;
        if super::space_directory::departure_is_proven(&self.app, room_id) {
            return Ok(None);
        }
        // Also reconcile valid held own messages from an older Ready index on
        // this app's first read; the bootstrap never consumes late arrivals.
        index::ensure_index_ready(&self.app, room_id)?;
        let position =
            self.app
                .store()
                .room_scoped_read_marker(local_account_id, room_id, channel_id)?;
        Ok(position.map(|position| {
            ScopedMessageCursor::new(position.created_at_ms, position.operation_id)
        }))
    }

    /// Bounds `channel_id`'s initial read marker by this device's first Space admission, if
    /// this device holds none there yet and `room_id` is a Space this
    /// device *synced* from a sibling device of the same account (design
    /// section 3.7, M8; review round 1, M1): the "first catch-up on a
    /// channel" hook `super::registry`'s own catch-up detection calls once
    /// it finds this device holding every head of a channel topic, and a
    /// `TopicPull` that ends complete calls the same way. A no-op once a
    /// marker already exists (one point read), and for any Space this device
    /// did not sync
    /// ([`hub_store::Store::room_scoped_room_origin`] reads anything but
    /// [`RoomScopedRoomOrigin::Synced`], including no record at all).
    ///
    /// The design's own scenario is a *new device* of an account that
    /// already has a Space: this catch-up hook exists so that device does
    /// not badge its whole retained backlog as unread the moment it syncs
    /// in. A Space this device itself created or joined has no such
    /// backlog to bound -- every message it has never read really is
    /// unread -- so an equal digest or a completed pull there must never
    /// silently mark it read on this device's behalf.
    ///
    /// Never fails loudly on a store fault here: called from deep inside
    /// sync/admission plumbing this slice does not own, so a fault only
    /// means this device's badge stays at "no marker yet" (every message
    /// counts unread, bounded the same way as ever) rather than aborting
    /// whatever caller triggered the catch-up.
    ///
    /// Returns whether the channel's first catch-up is settled: a marker
    /// exists now (written by this call or before). An empty catch-up records
    /// the minimum valid G9 position so the first live create stays unread,
    /// also after restart. `false` for a Space this device did not sync or a fault.
    pub(super) fn mark_channel_caught_up(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> bool {
        self.try_mark_channel_caught_up(room_id, channel_id)
            .unwrap_or(false)
    }

    fn try_mark_channel_caught_up(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<bool, ScopedRoomError> {
        self.try_mark_channel_caught_up_with_before_write(room_id, channel_id, || {})
    }

    pub(super) fn try_mark_channel_caught_up_with_before_write(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        before_write: impl FnOnce(),
    ) -> Result<bool, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let super::space_directory::ReadHintAdmission::Current(evidence_revision) =
            super::space_directory::read_hint_admission(&self.app, room_id)
        else {
            return Ok(false);
        };
        let store = self.app.store();
        if store
            .room_scoped_read_marker(local_account_id, room_id, channel_id)?
            .is_some()
        {
            return Ok(true);
        }
        let Some(origin) = store
            .room_scoped_room_origin(room_id)?
            .filter(|record| record.origin == RoomScopedRoomOrigin::Synced)
        else {
            return Ok(false);
        };
        index::ensure_index_ready(&self.app, room_id)?;
        // A live create can arrive before the first pull completes. Only the pre-admission
        // backlog is implicitly read; never move this boundary to that later arrival.
        let (created_at_ms, operation_id) = index::newest_listed(
            store,
            room_id,
            channel_id,
            origin.first_admitted_ms.saturating_sub(1),
        )?
        .unwrap_or_else(|| {
            // Local read positions require a nonzero id; (0, 1) is their minimum.
            let mut first_id = [0; 32];
            first_id[31] = 1;
            (0, RoomOperationId::from_bytes(first_id))
        });
        let candidate = RoomScopedReadMarkerPosition::new(created_at_ms, operation_id);
        before_write();
        if store
            .advance_room_scoped_read_marker_if_evidence_current(
                local_account_id,
                room_id,
                channel_id,
                candidate,
                evidence_revision,
            )?
            .is_none()
        {
            return Ok(false);
        }
        // No reader marked this one, so no reader updates the channel list's
        // unread count itself: the channel's own scope asks it to read the
        // list again (MC3 F1-c). The Space scope stays out, as for every
        // marker: nothing it stands for moved.
        self.app.sibling_wake.read_changed();
        let _ = self.app.publish_state_invalidation(
            local_account_id,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        );
        Ok(true)
    }
}

/// Adopts `reads`, the newest read position per channel this account's devices signed
/// (owner decision 2026-11-21): each channel's marker moves to `max(current, read)` under
/// G9 order, one store write per Space, and a channel it moves drops its late arrivals and
/// tells the channel list, the Space totals, the dashboard and the inbox, and dismisses the
/// channel's notices on this device ([`crate::ReadElsewhere`]). An older or equal
/// position changes nothing.
///
/// Returns the channels settled: adopted, already covered, or of a Space this account
/// left. A Space whose account evidence moved during the call is left out, for the next
/// pass. Costs one point read per channel; nothing per member.
pub(crate) fn adopt_sibling_reads(
    app: &crate::HubApp,
    reads: &crate::sibling_wake::ReadPositions,
) -> Result<Vec<(RoomId, RoomChannelId)>, ScopedReadMarkerError> {
    let local_account_id = app.scoped_room_runtime.local_account_id(app.store())?;
    let mut by_room = std::collections::BTreeMap::<RoomId, Vec<_>>::new();
    let mut settled = Vec::new();
    for (&(room_id, channel_id), &(created_at_ms, operation_id)) in reads {
        // A signed position always names a create; a zero id is no position at all.
        if operation_id.as_bytes() == &[0; 32] {
            settled.push((room_id, channel_id));
            continue;
        }
        by_room.entry(room_id).or_default().push((
            channel_id,
            RoomScopedReadMarkerPosition::new(created_at_ms, operation_id),
        ));
    }
    for (room_id, marks) in by_room {
        let evidence_revision = match super::space_directory::read_hint_admission(app, room_id) {
            super::space_directory::ReadHintAdmission::Current(revision) => revision,
            super::space_directory::ReadHintAdmission::Departed => {
                settled.extend(marks.iter().map(|(channel_id, _)| (room_id, *channel_id)));
                continue;
            }
            super::space_directory::ReadHintAdmission::Deferred => continue,
        };
        let Some(adopted) = app
            .store()
            .adopt_room_scoped_read_markers_if_evidence_current(
                local_account_id,
                room_id,
                &marks,
                evidence_revision,
            )?
        else {
            continue;
        };
        settled.extend(adopted.iter().map(|read| (room_id, read.channel_id)));
        let moved: Vec<_> = adopted
            .iter()
            .filter(|read| read.moved)
            .map(|read| StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: read.channel_id,
            })
            .collect();
        if moved.is_empty() {
            continue;
        }
        app.scoped_room_runtime.invalidate_dashboard(&moved);
        // No reader on this device marked these, so none updates its counts itself: each
        // moved channel's scope asks the channel list to read them again, as a first
        // catch-up does.
        for read in adopted.iter().filter(|read| read.moved) {
            app.read_elsewhere(
                local_account_id,
                crate::ReadElsewhere::Channel {
                    room_id,
                    channel_id: read.channel_id,
                },
            );
        }
        let _ = app.publish_state_invalidation(
            local_account_id,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::SpaceDashboard { room_id },
            ]
            .into_iter()
            .chain(moved),
        );
        tracing::info!(
            target: "hub_latency",
            room = %crate::latency_trace::Short(room_id.as_bytes()),
            "sibling.read.adopted"
        );
    }
    Ok(settled)
}
