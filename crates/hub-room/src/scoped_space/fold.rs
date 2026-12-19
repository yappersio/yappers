//! Pure, deterministic authority reducer for one Space on the scoped
//! protocol, genesis generation only (ADR 0055, plan slice S3): the joint
//! fold, which since plan slice S46h nothing in production runs. The
//! subject-model governance (`crate::governance`) and the content index
//! replaced it; it stays as the oracle both are tested against, compiled
//! only for tests and under the `fold-oracle` feature.
//!
//! [`reduce_scoped_space`] takes an unordered set of structurally valid,
//! signature-verified [`SignedRoomScopedOperation`]s for one room and folds
//! them into a [`ScopedSpaceState`]. The result is identical for any
//! permutation of the input: governance operations are folded first and
//! message-kind operations second (see "Two phases" below), and within each
//! phase operations are placed into one canonical order (a topological sort
//! over `previous_operation_id`/`causal_parents`, tie-broken by operation
//! ID, independent of input order), then repeatedly evaluated in that order
//! until a full pass admits nothing new, which makes the final state a
//! deterministic fixed point of the input set rather than of its arrival
//! order.
//!
//! [`reduce_scoped_space_extensible`] runs the same fold but returns a
//! [`ScopedSpaceReduction`], which also keeps every operation it could not
//! admit, and [`extend_scoped_space`] continues such a reduction's second
//! phase with new message-kind operations instead of refolding the whole set
//! (ADR 0055 plan slice S28b). That is exact only because every message-kind
//! fold (`MESSAGE`, `MODERATION`, `WRITER_LANE_CONTROL`) is independent of
//! the order its operations are applied in: admitting one never blocks
//! admitting another (an edit of a deleted message, a second tombstone and a
//! second `OPENED` of an open lane are all admitted, as no-ops where they
//! change nothing), and applying them commutes (a message's winning edit is
//! the one with the greatest `(created_at_ms, operation_id)`, never the one
//! applied last). Governance folds are not order-independent in that sense
//! -- several are plain overwrites that canonical order decides -- so any
//! governance operation always takes the full fold.
//!
//! [`authorize_scoped_operation`] is the pure per-operation decision this
//! reducer is built from: given the state admitted so far and one candidate
//! operation, it returns [`ScopedAuthorization::Admit`],
//! [`ScopedAuthorization::NoEffect`] (admitted as causal evidence only, see
//! "Denials" below), [`ScopedAuthorization::Pending`] (naming the exact
//! missing evidence, which may simply not have arrived yet), or
//! [`ScopedAuthorization::Reject`] (a permanent, typed reason). It
//! authenticates nothing: signature and historical-manifest verification
//! are the caller's responsibility, exactly as for every other
//! scoped-support helper in this crate.
//!
//! Non-claims: this module does not implement invite expiry beyond the
//! strict `[issued_at, expires_at)` window already checked by `hub-core`,
//! writer-lane rollover/repair, or any generation beyond genesis. Every one
//! of those is a typed [`ScopedRejectReason::Unsupported`] rejection, never a
//! panic. Message edit and delete (ADR 0055 plan slice S21) *are*
//! implemented: see [`authorize_message_edited`] and [`authorize_moderation`].
//! So is an attachment's own origin admission (ADR 0055 plan slice S23,
//! owner decision 21): see [`authorize_attachment`] for what that is -- and,
//! just as importantly, is not. So are kick, ban, unban and leave (plan
//! slice S31a, owner decision 28): see "Denials" below. So are roles and the
//! system Admin class (plan slice S33a, owner decision 30): see "Roles and
//! the Admin class" below. Writer lanes belong to membership incarnations
//! (plan slice S34b, owner decision 31): see "Writer lanes" below. A
//! channel's access list and private channels (plan slice S34c, owner
//! decision 32): see "Channel access" below. So are voice channels (plan
//! milestone M12): see "Voice channels" below. So are Space mailbox routes
//! (plan milestone M07): see "Space mailbox routes" below. So is history
//! entitlement (plan slice S35): see "History entitlement" below. So are
//! channel and Space names, topics and deletion, pins and reactions (plan
//! slices S41b and S42b): see "Channel and Space settings", "Pins" and
//! "Reactions" below. So are ownership transfers and invites
//! whose issuer lost the right to invite (plan slices S38 and S39): see
//! "Ownership" below.
//!
//! # Two phases
//!
//! The fold runs in two phases (ADR 0055 plan slice S30). Phase one folds
//! the governance operations (the Space and channel authority scopes) to
//! their fixed point; phase two folds the message-kind operations (writer
//! lane control, messages, edits, tombstones, attachments) to theirs against
//! the governance state phase one ended with; a final pass then records
//! every permanent rejection against the final state. Content is therefore
//! judged against final governance, never against whatever governance
//! canonical order happened to fold before it, which is what a revocation
//! concurrent with content needs in order to converge. While permissions
//! only grow, the result equals that of one fixed point over both kinds.
//!
//! The split is sound because governance is decidable from governance
//! alone. No governance authorization or fold reads what only content
//! populates (writer lanes, deleted messages, message edits, attachment
//! origins). Governance does resolve operation-id references against the
//! admitted set content shares -- its own direct dependencies, an
//! acceptance's or cancellation's invite, an access grant's membership or
//! role, an access revocation's grant, a sealed grant's recipient membership,
//! a kick's membership and an unban's bans -- but none of them admits on a content operation: a direct
//! dependency that resolves to an operation of another scope, content
//! included, is a `CrossScopeDependency` rejection
//! (see [`validate_governance_dependencies`]), and the others go on to look
//! the id up in governance state no content operation ever writes, or decode
//! it as the governance action it must be, which fails and rejects even for
//! content without effect. So content can only turn a governance verdict
//! from `Pending` into `Reject`, never into `Admit` or `NoEffect`: a fixed
//! point over both kinds admits exactly the governance phase one admits,
//! and a governance operation phase one leaves unadmitted is never
//! admissible against the final state either.
//!
//! # Denials
//!
//! A kick, ban or leave (ADR 0055 owner decision 28) ends its subject's
//! membership incarnation. A Space-scope operation of the subject keeps the
//! permission it had where the denial had seen it -- at or below the top of
//! its chain in the denial's causal past -- and loses it above. A channel's
//! operations lie outside what a Space-scope denial sees, so there it takes
//! by its signed time (ADR 0066, see "Losses in channels").

//! An operation that lost its permission this way is admitted *without
//! effect* ([`ScopedAuthorization::NoEffect`]) rather than rejected: it is
//! signed, well-formed causal evidence that other members may already have
//! built on, so it stays admitted and every operation naming it still
//! resolves, while nothing reads it as having happened. So is every
//! operation that rests on such an operation -- a join through an invite
//! without effect, an access grant naming a membership without effect,
//! content in the lane of a membership without effect, or in a lane whose
//! only access grant has none.
//!
//! A denial concurrent with operations of its subject makes them lose their
//! permission retroactively, which one pass over canonical order cannot see
//! when it folds such an operation first. Phase one therefore folds again
//! with every denial the previous pass admitted
//! enforced from the start, until a pass admits exactly what it enforced --
//! at once for a Space with neither -- or it would repeat an earlier pass
//! (see [`admit_enforcing`]). Each pass is a pure function of the operation
//! set, so the result is too.
//!
//! Content is judged in phase two against the final denials only, which
//! depends on nothing but final governance and the operation itself, and
//! keeps [`extend_scoped_space`] exact. Every other loss of permission
//! reaches a channel the same way (see "Losses in channels" below).
//!
//! # Channel key epochs
//!
//! A channel's key rotates when a member loses access (ADR 0055 owner
//! decision 20, plan slice S32), and every admitted epoch of it stays
//! resolvable by id ([`ScopedSpaceState::channel_key_epoch_by_id`]), current
//! or not: a channel object publication binds the epoch whose key encrypted
//! it, so what was written before a rotation is still opened with the key
//! it was written under. A successor announcement may name any admitted
//! epoch of its channel with a smaller number, not only the current one, so
//! of two concurrent rotations both are admitted; the channel's current
//! epoch is the admitted one with the highest number, and among equal
//! numbers the first one canonical order admits, which is the one a
//! rotation concurrent with it used to lose to. Sealed keys admit for any
//! admitted epoch of their channel. An operation naming an epoch waits
//! (`Pending`) while no announcement of it is admitted, is rejected when it
//! names another channel's epoch, and has no effect when only an
//! announcement without effect announced it. Epochs are governance, so a
//! publication is judged against the final epochs like every other piece of
//! governance it reads, which keeps [`extend_scoped_space`] exact.
//!
//! # Roles and the Admin class
//!
//! A role (ADR 0055 plan slice S33a, owner decision 30) is a named
//! permission mask in the Space scope, defined, updated and deleted by
//! `manage_roles` holders and assigned to one membership incarnation of a
//! member, with which the assignment ends. A system Admin holds every
//! assignable bit; only the owner appoints or removes one, and only the owner
//! kicks or bans one. A member's permission is the Space's default member
//! mask united with the masks of the roles it holds, every assignable bit for
//! an Admin and for the owner ([`ScopedSpaceState::permission_of`]).
//!
//! Grants count as the fold admits them, like memberships: an assignment, an
//! appointment and a role write give their bits from their admission on.
//! Revocations -- an unassignment, a role deletion, a mask reduction, an
//! Admin removal -- are judged at each operation's own position: one takes a
//! bit away from a Space-scope operation unless its own author had seen that
//! operation, so revoke beats a concurrent use; a channel's operations lie
//! outside what any Space-scope operation sees, so there a revocation takes a
//! bit by its signed time (see "Losses in channels" below).
//! Removal also beats a concurrent addition: an assignment or appointment
//! concurrent with an unassignment, deletion or removal of the same role and
//! subject has no effect, and a new one must follow the removal. Concurrent
//! updates of one role intersect their masks, and the one with the greatest
//! `(created_at_ms, operation_id)` names the role. Whether one operation had
//! seen another is read off the highest position of each Space-scope chain in
//! its causal past.
//!
//! An operation that would grant a bit its author lacks at its position has
//! no effect. Within held bits, an issuer may assign itself a role or update
//! a held role. Only the owner changes the owner's roles; the owner or a
//! standing Admin changes an Admin's roles. Holding every assignable bit
//! through roles does not make an issuer an Admin.
//! Each governance pass enforces from its start the role updates, deletions
//! and removals the previous pass admitted, as it does denials.
//!
//! # Losses in channels
//!
//! A channel's operations cannot show whether a Space-scope revocation had
//! seen them (ADR 0055 plan slice S34a, owner decision 33): no governance
//! operation names another scope's operation as a dependency (see
//! [`validate_governance_dependencies`]). So every loss reaches a channel by
//! its signed time (ADR 0066): an operation of the subject there that needs
//! what the loss took is refused when it is signed more than the clock skew
//! after the loss, and keeps what it had otherwise. A loss is a revocation,
//! one of its subjects, and what it takes from that subject: a denial the
//! membership incarnations it ends (an effective ban also every incarnation
//! no denial ended); an unassignment its assignment's role bits; a role
//! deletion the role's bits from every holder; an update the bits its mask
//! drops from the mask it had seen, from every holder; an Admin removal the
//! Admin class. A role or Admin loss takes a grant only while the grant
//! stands at it: never one that follows the loss, nor one whose incarnation
//! a denial the loss had seen ended. A governance pass judges a channel
//! against the losses the previous pass admitted (see [`ScopedLossIndex`]).
//!
//! Content is judged this way against final governance at its own lane
//! position, so [`extend_scoped_space`] stays exact: a publication needs
//! `send_message`, a tombstone of another member's message
//! `delete_others_messages`, from the standing of its lane's incarnation --
//! the default member mask, its roles and the Admin class. Judging an
//! operation against its author's losses reads a table of every account's
//! sources and losses built at most once for each state the fold reaches
//! ([`ScopedLossIndex`]), never a causal walk.
//!
//! # Writer lanes
//!
//! A writer lane belongs to its author's membership incarnation (ADR 0055
//! plan slice S34b, owner decision 31): its scope names the operation that
//! founded the incarnation -- the Space genesis for the owner, the accepting
//! `TARGET_INVITE_ACCEPTED` for anyone else -- and its authority names that
//! same operation as a public one. A lane naming anything but an incarnation
//! of its own author is rejected, and one naming an incarnation without
//! effect has none either. Access to the channel is not part of the lane's
//! identity: its operations hold access at their own position (see "Channel
//! access" below and [`lane_standing`]), and wait while nothing gives them any.
//! A denial ends every lane of the incarnation it ends past its window (ADR
//! 0066), and a member who joins again writes in the lanes of its new
//! incarnation. Every sealed channel epoch key likewise names its
//! recipient's incarnation.
//!
//! # Channel access
//!
//! A channel's access list lives in its own scope (ADR 0055 plan slice S34c,
//! owner decision 32): `CHANNEL_ACCESS_GRANTED` names one membership
//! incarnation of a member, a role or everyone, read-write or read-only, and
//! `CHANNEL_ACCESS_REVOKED` ends one such grant. An account has access to a
//! channel when it is the owner, an effective Admin, or a member whose
//! current incarnation a live member grant names, who holds a role a live
//! role grant names, or while a live grant to everyone stands
//! ([`ScopedSpaceState::channel_access`]); it reads and writes when any of
//! those is read-write, the owner and the Admin class always. A grant is live
//! until a revocation of it is admitted, and a grant concurrent with a
//! revocation of the same grantee -- neither in the other's causal past, both
//! in the channel's one scope -- has no effect, as removal beats a concurrent
//! addition for roles. A channel with no live grant to everyone is private
//! ([`ScopedSpaceState::is_private`]).
//!
//! Content needs access and a publication read-write access beside
//! `send_message`; channel governance needs access beside its own bit:
//! `manage_channels` to grant, revoke, announce an epoch or place the
//! channel, and none to seal an epoch key to a device. Creating the
//! channel needs no access, and its creator's first operation after the
//! creation may grant the creator itself access with `manage_channels`
//! alone, which is how a member outside the Admin class founds a private
//! channel it can read.
//!
//! Access is judged at each operation's own position, like permission bits
//! (see "Losses in channels" above): a revocation is a loss of its grant's
//! access for each of its subjects -- a member grant's incarnation, the
//! holders of a role grant's role, every member for a grant to everyone; a
//! role's unassignment or deletion takes the access a role grant gave
//! through it, and an Admin removal the Admin class's.
//!
//! # Voice channels
//!
//! A channel's type is the one its `CHANNEL_CREATED` names (plan milestone
//! M12), text or voice, and no later operation carries or changes it. Who
//! sees a voice channel follows its access exactly as for a text channel.
//! Taking part is [`ScopedSpaceState::voice_standing`]: an account that
//! reads the channel and holds `join_voice` listens, and one that also reads
//! and writes it and holds `speak` speaks; the owner and the Admin class
//! always speak. A role or a revocation that takes `speak` away mutes, one
//! that takes `join_voice` or access away removes. Voice itself never enters
//! this reducer, and a voice channel admits no content yet: a message, an
//! edit, an attachment or a tombstone in one is rejected
//! (`VoiceChannelContent`).
//!
//! # History entitlement
//!
//! What of a channel's history an account reads (ADR 0055 plan slice S35)
//! is [`ScopedSpaceState::channel_history`]: all of it for the owner and the
//! Admin class, and otherwise the most a live access source reaching it
//! gives. A grant to a member or a role gives what its own `history` field
//! says; a grant to everyone -- an open channel -- gives what the member's
//! join gives, and no more than the grant's own field. A join gives the
//! Space's history policy in its own acceptance's causal past: of the
//! `SPACE_HISTORY_POLICY_SET`s with effect there, the one the fold applied
//! last, and `ALL_RETAINED` when there is none, so a join concurrent with a
//! policy change follows only what it had seen, and a rejoin is judged
//! afresh ([`ScopedSpaceState::join_history`]). The policy itself needs
//! `manage_space` and folds by the plain overwrite the join policy does
//! ([`ScopedSpaceState::history_policy`]).
//!
//! `ALL_RETAINED` reads every retained epoch; `FROM_GRANT` is shown only the
//! channel content from its anchor -- the join acceptance or the grant it
//! reads under -- on ([`ScopedChannelHistory::shows`]), and nothing before
//! is hidden from admission, which dependencies still need. No content
//! operation can causally include its anchor: a writer lane's operations
//! name only operations of their own lane as dependencies (see
//! [`validate_direct_dependencies`]), so nothing places content relative to a
//! join or a grant, and the content's signed creation time against the
//! anchor's decides instead. Neither is a cryptographic boundary inside the
//! epoch current at the anchor, whose key the reader holds: like Matrix's
//! `joined` history visibility it relies on honest clients, and any member
//! can hand history on anyway.
//!
//! # Channel and Space settings
//!
//! A channel's name and topic are `CHANNEL_UPDATED` controls in its own
//! authority scope (ADR 0055 plan slice S41b), so only its readers ever
//! learn them, and the Space's name is a `SPACE_UPDATED` in the Space scope.
//! Each field is a plain overwrite in canonical order, as for categories,
//! and an empty topic clears the topic. A channel update needs
//! `manage_channels` and access to the channel, a Space update
//! `manage_space`, and one whose author lost them concurrently has no
//! effect.
//!
//! `CHANNEL_ARCHIVED` deletes a channel and `SPACE_ARCHIVED`, which only the
//! owner authors, the Space: terminal and idempotent, the first one the fold
//! applies is kept ([`ScopedSpaceState::is_channel_archived`],
//! [`ScopedSpaceState::is_archived`]). Nothing admits differently once
//! either stands -- an update concurrent with or after a deletion is
//! admitted but never shown -- while nobody takes part in a deleted
//! channel's voice ([`ScopedSpaceState::voice_standing`]) or types in it
//! ([`ScopedSpaceState::typing_standing`]). Hiding what a deletion deletes
//! is the read side's.
//!
//! # Pins
//!
//! A channel's pins are an observed-remove set in its authority scope (ADR
//! 0055 plan slice S41b): `MESSAGE_PINNED` names a message create, which
//! governance cannot read and never resolves, and `MESSAGE_UNPINNED` names
//! one pin of the same channel in its causal past, which it ends. A pin
//! concurrent with an unpin stays live, and a pin following a live pin of
//! the same message is refused as a duplicate. Both need
//! `delete_others_messages` and access to the channel
//! ([`ScopedSpaceState::live_pins`]).
//!
//! An app room's pin (plan slice S1) is a `CHANNEL_APP_SET` in its own
//! channel's authority scope: one latest-state record per channel. It needs
//! `install_app` (which `manage_space` implies) and access to the channel.
//! The epoch never moves back (HUNT-apps-7): a pin below the current pin's
//! epoch is refused, and of concurrent pins the higher epoch is current. The
//! app's mode is fixed for the life of an epoch (HUNT-apps-10/11): a pin of
//! the current epoch keeps its mode, so changing it takes a new epoch
//! ([`ScopedSpaceState::channel_app`], `scoped_space::app_pin_refusal`).
//!
//! # Reactions
//!
//! Since #51 a reaction is no lane content: it travels as a signed
//! latest-state record outside every scope (`hub_core::room_scoped_reaction`),
//! which the fold never sees. A `REACTION` publication of an older build is
//! of a kind this build does not know.
//!
//! # Removed devices
//!
//! A device its account removed is no loss here (ADR 0062): the caller
//! refuses every operation it signed at or after its removal before the fold
//! sees it, and the fold never judges its past again.
//!
//! # Ownership
//!
//! The owner hands the Space to another member with an
//! `OWNERSHIP_OFFERED` naming the new owner and the membership
//! incarnation that makes it one (ADR 0055 plan slice S38). The Space's
//! ownership is a chain: its genesis makes the founder owner, and each
//! transfer with effect hands over the link before it. Every rule that says
//! "owner" reads that chain, never the genesis author: the owner now
//! ([`ScopedSpaceState::owner_account_id`]) holds every bit, reads and
//! writes every channel, appoints and removes Admins and deletes the Space.
//!
//! An operation of the Space scope stands as the owner's where its author
//! owns a link it had seen that no handover the fold knows hands over
//! without having seen the operation, as a revocation takes a grant (see
//! "Roles and the Admin class"). Only the owner offers the Space, never to
//! itself (ADR 0063); the heir's acceptance of an offer with effect hands it
//! over, unless the acceptance had seen a close of the offer or a denial
//! that took the incarnation the offer names; of two acceptances of one
//! link, canonical order admits the first (the evaluator has a dispute
//! instead: its difference 9). The old owner stays a member of its
//! incarnation -- the genesis for the founder -- with no Admin appointment
//! unless one exists, and an operation it signed without having been owner
//! there, or after a handover took the ownership, stands as a member's that
//! had held every bit. A denial of an owner it faces has no effect -- the
//! owner of the latest link it had seen, or of a later link that had not
//! seen the denial, so a lagging kick of the new owner, or a lagging leave
//! of the heir, meets the owner too (see
//! [`ScopedSpaceState::owner_facing`]) -- and so has a role assigned to the
//! owner the assignment had seen.
//!
//! An acceptance reaches a channel as every other loss does, by its signed
//! time (see "Losses in channels"): the ownership it took counts there, and
//! for the content judge, as an Admin appointment of the old owner's
//! incarnation that the acceptance removed.
//!
//! An acceptance also rests on its invite's issuer's right to invite (plan
//! slice S39): a denial of the issuer that had seen the invite, a role or
//! Admin revocation, or a transfer of the issuer's ownership leaves the
//! acceptance without effect when it takes `invite` from the issuer there
//! and lies in the acceptance's causal past -- a loss concurrent with the
//! acceptance keeps it, however either is dated (ADR 0055 decision 92 as
//! amended 2026-11-12). An invite the owner issued thus loses effect only
//! through a transfer, and only when the old owner's member standing lacks
//! `invite`.
//!
//! # Content judge
//!
//! How a writer-lane position stands against final governance (plan slice
//! S46b) lives in the `judge` module, which reads governance through the
//! [`GovernanceView`] trait this fold implements; [`lane_standing_at`]
//! judges one position. The `profile` module turns those judgments into a
//! lane chain's segments ([`lane_profile`]) and gives a
//! forked chain's fork verdict ([`LaneChainOperations::forks`]), and the
//! `fingerprint` module digests what a (channel, account) pair's lanes are
//! judged against ([`content_fingerprint`]). This fold's own content
//! judgment is the judge's.

use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
use hub_core::space_infrastructure::RoomSpaceInfrastructureSetAction;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, OnceLock},
};

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationError, ChannelPublicationKind,
        decode_scoped_channel_publication, validate_channel_message_edit_context,
    },
    channel_tombstone::{
        ChannelTombstoneError, decode_scoped_channel_tombstone, validate_channel_tombstone_context,
    },
    codec::CanonicalWireError,
    ids::{RoomChannelId, RoomId},
    room_category::derive_room_category_id,
    room_operation::RoomOperationKind,
    room_permissions::RoomHistoryEntitlement,
    room_scope::RoomScopeKind,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, DecodedRoomScopedControlAction,
        RoomAdminAppointedAction, RoomAdminRemovedAction, RoomCategoryArchivedAction,
        RoomCategoryCreatedAction, RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction,
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelAccessRevokedAction,
        RoomChannelAppSetAction, RoomChannelPlacementSetAction, RoomIconId, RoomMemberPurgedAction,
        RoomMessagePinnedAction, RoomMessageUnpinnedAction, RoomObservedUnbanAction,
        RoomOwnershipAcceptedAction, RoomOwnershipOfferClosedAction, RoomOwnershipOfferedAction,
        RoomRoleAssignedAction, RoomRoleColor, RoomRoleDefinedAction, RoomRoleDeletedAction,
        RoomRoleUnassignedAction, RoomRoleUpdatedAction, RoomScopedDenialAction,
        RoomScopedDenialKind, RoomScopedJoinPolicy, RoomSoundClipRef, RoomSoundEmoji,
        RoomSoundName, RoomTargetInviteAcceptanceAction, RoomTargetInviteCancellationAction,
        decode_room_scoped_control_action, validate_admin_removal_context,
        validate_category_created_context, validate_channel_access_revocation_context,
        validate_channel_created_context, validate_channel_key_epoch_context,
        validate_device_past_fixed_context, validate_message_unpin_context,
        validate_ownership_acceptance_context, validate_ownership_offer_closed_context,
        validate_ownership_offer_context, validate_role_reference_context,
        validate_role_unassignment_context, validate_scoped_denial_context,
        validate_space_created_context, validate_target_invite_acceptance_context,
        validate_target_invite_cancellation_context,
    },
    room_scoped_governance::{ChannelField, SubjectKey, decode_governance_record_body},
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
    room_scoped_writer::{
        RoomScopedWriterActionKind, RoomScopedWriterShapeError, decode_room_scoped_writer_anchored,
        decode_room_scoped_writer_keys_sealed, decode_room_scoped_writer_opened,
        room_scoped_writer_action_kind,
    },
};

use super::{
    judge::{
        ChainAnchors, ChannelAccess, RecordVerdict, Standing, both, channel_access,
        lane_permission_at, lane_time_thresholds,
    },
    profile::lane_losses,
    *,
};

// The content judge's constructors only the fold uses: what a grant's mode
// gives, the mode an access level reads as, a standing no missing record
// decides, and one incarnation's access joined into another's.

impl AccessLevel {
    /// What a grant of `mode` gives.
    fn of(mode: RoomChannelAccessMode) -> Self {
        if mode == RoomChannelAccessMode::READ_WRITE {
            Self::Write
        } else {
            Self::Read
        }
    }

    /// The mode it reads as, `None` for no access.
    fn mode(self) -> Option<RoomChannelAccessMode> {
        match self {
            Self::None => None,
            Self::Read => Some(RoomChannelAccessMode::READ_ONLY),
            Self::Write => Some(RoomChannelAccessMode::READ_WRITE),
        }
    }
}

impl ChannelAccess {
    /// Joins `other`, what one membership incarnation gives, which counts
    /// for sure only when the incarnation is held for sure.
    fn absorb(&mut self, other: Self, sure: bool) {
        if sure {
            self.kept = self.kept.max(other.kept);
        }
        self.reach = self.reach.max(other.reach);
        self.had = self.had.max(other.had);
    }
}

impl Standing {
    /// Neither a member there nor ever one, so `lost` means nothing.
    const NONE: Self = Self {
        kept: None,
        reach: None,
        had: None,
        lost: ScopedRejectReason::AfterDenialCutoff,
        access: ChannelAccess::NONE,
    };

    /// A standing no missing record decides: `kept` there for sure, having
    /// held `had` before `lost` took bits away, with no channel access.
    fn settled(
        kept: Option<RoomPermissions>,
        had: Option<RoomPermissions>,
        lost: ScopedRejectReason,
    ) -> Self {
        Self {
            kept,
            reach: kept,
            had,
            lost,
            access: ChannelAccess::NONE,
        }
    }
}

/// Bounds the number of operations accepted by one [`reduce_scoped_space`]
/// call. Chosen to match [`crate::MAX_SCOPED_LOG_ACTIONS`], the existing
/// per-document scope-log action bound: this reducer processes at most one
/// room's genesis-generation operations across all three scopes (space
/// governance, channel authority, writer lane), the same order of magnitude
/// as one scope-log document's own action limit.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_SCOPED_SPACE_OPERATIONS: usize = crate::MAX_SCOPED_LOG_ACTIONS;

/// One admitted `ATTACHMENT` publication's writer scope (ADR 0055 plan
/// slice S23, owner decision 21): the exact (channel, account, membership
/// incarnation) triple [`writer_lane_context`] resolved when this origin was
/// admitted (plan slice S34b, owner decision 31) -- the same shape
/// [`ScopedSpaceState::writer_lane_devices`] already keys on. This is the
/// entire admission fact this reducer keeps about an attachment; see
/// [`authorize_attachment`]'s doc comment for what it deliberately does not
/// keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentOrigin {
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub membership_operation_id: RoomOperationId,
}

/// The Space's current join-policy operation (ADR 0055 plan slice S25a,
/// owner decision 23): the exact `SPACE_JOIN_POLICY_SET` operation id that
/// set the current policy, alongside the policy value itself.
/// `SPACE_JOIN_POLICY_SET` folds by the same plain-overwrite rule as
/// `CategoryUpdated`/`ChannelPlacementSet`/`SpaceAvatarSet` (see
/// [`apply_admitted_governance`]): it carries no reference to "the state it
/// expected to update", so two concurrent sets simply both apply in
/// [`reduce_scoped_space`]'s canonical operation order, and whichever is
/// last to apply wins. `None` on [`ScopedSpaceState`] (no
/// `SPACE_JOIN_POLICY_SET` admitted yet) reads as `INVITE_ONLY` -- see
/// [`ScopedSpaceState::join_policy`] -- a Space is invite-only until its
/// owner opens it, never the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSpaceJoinPolicyState {
    pub operation_id: RoomOperationId,
    pub policy: RoomScopedJoinPolicy,
}

/// One `MESSAGE_PINNED` with effect (ADR 0055 plan slice S41b): the message
/// create it names and every `MESSAGE_UNPINNED` with effect naming it. It is
/// live while no unpin names it; an ended pin stays, so a later pin can be
/// judged against what its own causal past held live.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedPin {
    message_create_operation_id: RoomOperationId,
    unpins: BTreeSet<RoomOperationId>,
}

/// One admitted denial with effect (ADR 0055 owner decision 28): a kick,
/// ban or leave of `subject_account_id`, the tops of the subject's
/// Space-scope chains in its causal past, and the membership incarnations
/// it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceDenial {
    pub kind: RoomScopedDenialKind,
    pub subject_account_id: AccountId,
    /// The subject's Space-scope chains, by (device, generation), at their
    /// tops in the denial's causal past: what it had seen of them.
    pub space_tops: BTreeMap<(DeviceId, u32), u64>,
    /// The founding operations of the incarnations this denial ends: the one
    /// a kick or a leave names, every incarnation of its subject founded in
    /// its causal past that no denial there already ended, and every one
    /// concurrent with it (deep audit 2026-11-12, H1 and L3).
    pub ended: BTreeSet<RoomOperationId>,
    /// Where the denial stands in the Space scope, which tells whether a
    /// later revocation had seen it (ADR 0055 plan slice S34a), and whether
    /// it had seen a transfer to its subject or an acceptance of its
    /// subject's invite (plan slices S38 and S39).
    place: ScopedSpacePlace,
}

impl ScopedSpaceDenial {
    /// The top of the subject's Space-scope chain on `device` at
    /// `generation` the denial had seen, 0 for none.
    fn space_top(&self, device: DeviceId, generation: u32) -> u64 {
        self.space_tops
            .get(&(device, generation))
            .copied()
            .unwrap_or(0)
    }
}

/// One ownership handover with effect (ADR 0063), keyed by its acceptance:
/// the ownership record it hands over -- the genesis, or the acceptance
/// that made the offering account owner -- the old and the new owner, the
/// membership incarnation the offer named, and where the acceptance stands,
/// which tells what it had seen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedOwnershipTransfer {
    from: RoomOperationId,
    old_owner: AccountId,
    new_owner: AccountId,
    membership_operation_id: RoomOperationId,
    place: ScopedSpacePlace,
}

/// One ownership offer with effect (ADR 0063): the link its author owned
/// at it, its author, the heir and the incarnation it names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedOwnershipOffer {
    from: RoomOperationId,
    author: AccountId,
    heir: AccountId,
    membership_operation_id: RoomOperationId,
}

/// One link of the Space's chain of ownership (ADR 0055 plan slice S38):
/// its genesis, or a transfer with effect handing over the link before;
/// whom it makes owner under which membership incarnation, and, for a
/// transfer, where it stands.
struct ScopedOwnership<'a> {
    record: RoomOperationId,
    owner: AccountId,
    membership_operation_id: RoomOperationId,
    place: Option<&'a ScopedSpacePlace>,
}

/// Why the Space's ownership does not stand for a Space-scope operation's
/// author at the operation's own position (ADR 0055 plan slice S38).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unowned {
    /// A transfer that had not seen the operation took every link the
    /// author owned there.
    Lost,
    /// The author owned no link it had seen there.
    Never,
}

/// One Space-scope author chain: account, device and device generation.
type SpaceChain = (AccountId, DeviceId, u32);

/// One effective sibling fix of a removed device's past (ADR 0062 R3): the
/// device's Space-scope operations in its causal past, and the top it names
/// for each of the device's chains (the Space's included), by scope id.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedDeviceFix {
    /// The fixes of the same device by other author devices in this fix's
    /// causal past: a fix that had seen one keeps nothing new (C1).
    past_fixes: BTreeSet<RoomOperationId>,
    /// The device that authored the fix.
    author: SpaceChain,
    tops: BTreeMap<hub_core::ids::RoomScopeId, RoomOperationId>,
}

/// Every effective fix, by the removed device it fixes and its own id.
type DeviceFixes = BTreeMap<SpaceChain, BTreeMap<RoomOperationId, ScopedDeviceFix>>;

/// Where one Space-scope operation stands (ADR 0055 plan slice S33a): its
/// own chain position and, for every Space-scope chain its causal past
/// holds, the highest `author_seq` of it there. An operation at or below
/// that position of its own chain is one this operation's author had seen
/// -- the measure a denial's cutoffs state explicitly, under which a device
/// forking its own chain can place a fork beneath what was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedSpacePlace {
    chain: SpaceChain,
    author_seq: u64,
    seen: Arc<BTreeMap<SpaceChain, u64>>,
    /// The operation's own signing time: what orders a loss concurrent with
    /// an acceptance against it (plan slice S39, see [`RoleView`]).
    created_at_ms: u64,
}

impl ScopedSpacePlace {
    fn of(state: &ScopedSpaceState, operation: &SignedRoomScopedOperation) -> Self {
        let body = &operation.unsigned.id_body;
        Self {
            chain: space_chain(body),
            author_seq: body.author_seq,
            seen: Arc::new(space_positions(state, operation)),
            created_at_ms: body.created_at_ms,
        }
    }

    /// [`Self::of`] measured on `operation`'s own scope: for a channel
    /// record, the positions of that channel's chains in its causal past.
    /// Two such places compare only within one scope.
    fn in_own_scope(state: &ScopedSpaceState, operation: &SignedRoomScopedOperation) -> Self {
        let body = &operation.unsigned.id_body;
        let mut seen = BTreeMap::new();
        for ancestor_id in causal_past(state, operation) {
            let Some(ancestor) = state.admitted.get(&ancestor_id) else {
                continue;
            };
            let ancestor = &ancestor.unsigned.id_body;
            if ancestor.scope != body.scope {
                continue;
            }
            let position = seen.entry(space_chain(ancestor)).or_insert(0);
            *position = ancestor.author_seq.max(*position);
        }
        Self {
            chain: space_chain(body),
            author_seq: body.author_seq,
            seen: Arc::new(seen),
            created_at_ms: body.created_at_ms,
        }
    }

    /// Whether this operation's author had seen the operation at `other`.
    fn has_seen(&self, other: &Self) -> bool {
        holds_position(&self.seen, other.chain, other.author_seq)
    }

    /// Whether this operation's author had seen `operation`, which it can
    /// only have if `operation` is in the Space scope.
    fn has_seen_operation(&self, operation: &RoomScopedOperationIdBody) -> bool {
        operation.scope.kind == RoomScopeKind::SPACE_GOVERNANCE
            && holds_position(&self.seen, space_chain(operation), operation.author_seq)
    }
}

/// One role write with effect, its definition or an update (ADR 0055 plan
/// slice S33a, owner decision 30), with the look it sets beside the name
/// (test round 1, T10).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedRoleWrite {
    name: RoomChannelName,
    permissions: RoomPermissions,
    color: Option<RoomRoleColor>,
    badge: Option<RoomIconId>,
    hoist: bool,
    created_at_ms: u64,
    place: ScopedSpacePlace,
    /// The bits of the role's mask as this write had seen it -- its frontier
    /// among the role's writes this one had seen -- that this write's mask
    /// drops (ADR 0055 plan slice S34a): what an update reducing the mask
    /// takes from every holder. None for a definition.
    removed: RoomPermissions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedPermissionWrite {
    allow: RoomPermissions,
    deny: RoomPermissions,
    place: ScopedSpacePlace,
    removed_allow: RoomPermissions,
    added_deny: RoomPermissions,
}

type OverrideWrites = BTreeMap<
    (RoomChannelId, RoomPermissionOverrideTarget),
    BTreeMap<RoomOperationId, ScopedPermissionWrite>,
>;

fn permission_frontier(
    writes: &BTreeMap<RoomOperationId, ScopedPermissionWrite>,
) -> Vec<(RoomOperationId, &ScopedPermissionWrite)> {
    writes
        .iter()
        .filter(|(id, write)| {
            !writes
                .iter()
                .any(|(other_id, other)| other_id != *id && other.place.has_seen(&write.place))
        })
        .map(|(id, write)| (*id, write))
        .collect()
}

fn permission_pair(
    writes: &BTreeMap<RoomOperationId, ScopedPermissionWrite>,
    fallback: RoomPermissions,
) -> (RoomPermissions, RoomPermissions) {
    let latest = permission_frontier(writes);
    (
        latest
            .iter()
            .map(|(_, write)| write.allow)
            .reduce(RoomPermissions::intersection)
            .unwrap_or(fallback),
        latest
            .iter()
            .fold(RoomPermissions::NONE, |deny, (_, write)| {
                deny.union(write.deny)
            }),
    )
}

fn everyone_layer(
    writes: &BTreeMap<RoomOperationId, ScopedPermissionWrite>,
    genesis: RoomPermissions,
) -> (RoomPermissions, RoomPermissions, Vec<GrantLoss>) {
    let standing = permission_pair(writes, genesis).0;
    let had = writes
        .values()
        .fold(genesis, |mask, write| mask.union(write.allow));
    let losses = writes
        .iter()
        .flat_map(|(id, write)| {
            let later = later_writes(writes, *id, |other| other.allow);
            super::judge::split_restored(write.removed_allow, &later, |a, b| {
                writes[&a].place.has_seen(&writes[&b].place)
            })
            .into_iter()
            .map(|(restored_by, bits)| GrantLoss {
                revocation_id: *id,
                bits,
                reduction: true,
                restored_by,
            })
        })
        .collect();
    (standing, had, losses)
}

/// The writes among `writes` that had seen `id`'s, as
/// [`super::judge::split_restored`] reads them, with the bits `gives` says
/// each gives (ADR 0066).
fn later_writes(
    writes: &BTreeMap<RoomOperationId, ScopedPermissionWrite>,
    id: RoomOperationId,
    gives: impl Fn(&ScopedPermissionWrite) -> RoomPermissions,
) -> Vec<(RoomOperationId, u64, RoomOperationId, RoomPermissions)> {
    let place = &writes[&id].place;
    writes
        .iter()
        .filter(|(other_id, other)| **other_id != id && other.place.has_seen(place))
        .map(|(other_id, other)| {
            (
                *other_id,
                other.place.created_at_ms,
                *other_id,
                gives(other),
            )
        })
        .collect()
}

fn override_layer(
    writes: &BTreeMap<RoomOperationId, ScopedPermissionWrite>,
) -> super::judge::PermissionOverrideLayer {
    let (allow, deny) = permission_pair(writes, RoomPermissions::NONE);
    let had_allow = writes
        .values()
        .fold(RoomPermissions::NONE, |mask, write| mask.union(write.allow));
    let saw = |a: RoomOperationId, b: RoomOperationId| writes[&a].place.has_seen(&writes[&b].place);
    let losses = writes
        .iter()
        .flat_map(|(id, write)| {
            let mut split: BTreeMap<Option<RoomOperationId>, (RoomPermissions, RoomPermissions)> =
                BTreeMap::new();
            let allow = later_writes(writes, *id, |later| later.allow);
            for (restored_by, bits) in
                super::judge::split_restored(write.removed_allow, &allow, saw)
            {
                let entry = split
                    .entry(restored_by)
                    .or_insert((RoomPermissions::NONE, RoomPermissions::NONE));
                entry.0 = entry.0.union(bits);
            }
            let deny = later_writes(writes, *id, |later| {
                RoomPermissions::ALL_ASSIGNABLE.difference(later.deny)
            });
            for (restored_by, bits) in super::judge::split_restored(write.added_deny, &deny, saw) {
                let entry = split
                    .entry(restored_by)
                    .or_insert((RoomPermissions::NONE, RoomPermissions::NONE));
                entry.1 = entry.1.union(bits);
            }
            split
                .into_iter()
                .map(|(restored_by, (dropped_allow, added_deny))| {
                    super::judge::PermissionOverrideLoss {
                        revocation_id: *id,
                        dropped_allow,
                        added_deny,
                        restored_by,
                    }
                })
        })
        .collect();
    super::judge::PermissionOverrideLayer {
        active: true,
        allow,
        deny,
        had_allow,
        losses,
    }
}

/// One role whose definition has effect (ADR 0055 plan slice S33a, owner
/// decision 30): every write of it with effect, keyed by operation id, the
/// definition's being the role id, and every deletion of it with effect.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedRoleRecord {
    writes: BTreeMap<RoomOperationId, ScopedRoleWrite>,
    deletions: BTreeMap<RoomOperationId, ScopedSpacePlace>,
}

/// One write of a sound's name and emoji with effect, its add or an update
/// (soundboard design 2.3).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedSoundWrite {
    name: RoomSoundName,
    emoji: Option<RoomSoundEmoji>,
    created_at_ms: u64,
    place: ScopedSpacePlace,
}

/// One sound whose add has effect (soundboard design 2.3): what the add
/// fixes, every write of its name and emoji with effect, the add's being the
/// sound id, and every removal of it with effect.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedSoundRecord {
    clip: RoomSoundClipRef,
    uploader: AccountId,
    created_at_ms: u64,
    writes: BTreeMap<RoomOperationId, ScopedSoundWrite>,
    removals: BTreeMap<RoomOperationId, ScopedSpacePlace>,
}

impl ScopedSoundRecord {
    /// The sound as it stands: of its writes no other one had seen, the one
    /// with the greatest `(created_at_ms, operation_id)` names it, as a
    /// role's name is read. `None` once removed: a removal is terminal.
    fn resolve(&self, sound_id: RoomOperationId) -> Option<ScopedSpaceSound> {
        if !self.removals.is_empty() {
            return None;
        }
        let (_, namer) = self
            .writes
            .iter()
            .filter(|(write_id, write)| {
                !self.writes.iter().any(|(other_id, other)| {
                    other_id != *write_id && other.place.has_seen(&write.place)
                })
            })
            .max_by_key(|(write_id, write)| (write.created_at_ms, **write_id))?;
        Some(ScopedSpaceSound {
            sound_id,
            name: namer.name.clone(),
            emoji: namer.emoji.clone(),
            clip: self.clip,
            uploader: self.uploader,
            created_at_ms: self.created_at_ms,
        })
    }
}

/// Of `writes`, a set of one role's writes, the ones no other one there
/// follows: the frontier whose masks intersect and whose greatest
/// `(created_at_ms, operation_id)` names the role.
fn role_frontier<'a>(
    writes: &[(RoomOperationId, &'a ScopedRoleWrite)],
) -> Vec<(RoomOperationId, &'a ScopedRoleWrite)> {
    writes
        .iter()
        .filter(|(operation_id, write)| {
            !writes.iter().any(|(other_id, other)| {
                other_id != operation_id && other.place.has_seen(&write.place)
            })
        })
        .copied()
        .collect()
}

/// The mask `writes`, a set of one role's writes, resolve it to: their
/// frontier's masks intersected, no bit at all for no write.
fn frontier_mask(writes: &[(RoomOperationId, &ScopedRoleWrite)]) -> RoomPermissions {
    role_frontier(writes)
        .into_iter()
        .map(|(_, write)| write.permissions)
        .reduce(RoomPermissions::intersection)
        .unwrap_or(RoomPermissions::NONE)
}

/// One role assignment or Admin appointment with effect (ADR 0055 plan
/// slice S33a, owner decision 30): the role, `None` for an appointment, and
/// the subject's membership incarnation it names, with which it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedRoleGrant {
    role_id: Option<RoomOperationId>,
    account_id: AccountId,
    membership_operation_id: RoomOperationId,
    place: ScopedSpacePlace,
}

/// One role unassignment or Admin removal with effect (ADR 0055 plan slice
/// S33a, owner decision 30): the role and subject of the grant it names, the
/// role `None` for an Admin removal. It ends every grant of that role to
/// that subject that does not follow it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedRoleRemoval {
    role_id: Option<RoomOperationId>,
    account_id: AccountId,
    place: ScopedSpacePlace,
}

impl ScopedRoleRemoval {
    /// Whether this removal ends `grant`: a grant of its role and subject
    /// that does not follow it.
    fn ends(&self, grant: &ScopedRoleGrant) -> bool {
        self.role_id == grant.role_id
            && self.account_id == grant.account_id
            && !grant.place.has_seen(&self.place)
    }
}

/// One effective `CHANNEL_ACCESS_GRANTED` (ADR 0055 plan slices S34b, S34c
/// and S35): its channel, whom it grants access there, how far that access
/// goes and how much of the channel's history it gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScopedAccessGrant {
    channel_id: RoomChannelId,
    grantee: RoomChannelAccessGrantee,
    mode: RoomChannelAccessMode,
    history: RoomHistoryEntitlement,
}

/// One effective `CHANNEL_ACCESS_REVOKED` (ADR 0055 plan slice S34c): its
/// channel, the grant it ends and that grant's grantee, and every operation
/// in its causal past, which tells a grant of the same grantee it saw from
/// one concurrent with it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedAccessRevocation {
    channel_id: RoomChannelId,
    grant_operation_id: RoomOperationId,
    grantee: RoomChannelAccessGrantee,
    past: Arc<BTreeSet<RoomOperationId>>,
}

/// Denials, role updates and deletions, role and
/// Admin removals, channel access revocations, device losses and ownership
/// transfers an earlier pass of the same governance phase admitted with
/// effect, enforced from the start of the next pass (see "Denials", "Roles
/// and the Admin class", "Losses in channels", "Channel access", "Device
/// losses" and "Ownership" in the module documentation and
/// [`admit_enforcing`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ScopedEnforcement {
    denials: BTreeMap<RoomOperationId, ScopedSpaceDenial>,
    roles: BTreeMap<RoomOperationId, ScopedRoleRecord>,
    everyone_writes: BTreeMap<RoomOperationId, ScopedPermissionWrite>,
    override_writes: OverrideWrites,
    role_removals: BTreeMap<RoomOperationId, ScopedRoleRemoval>,
    access_revocations: BTreeMap<RoomOperationId, ScopedAccessRevocation>,
    transfers: BTreeMap<RoomOperationId, ScopedOwnershipTransfer>,
    device_fixes: DeviceFixes,
    /// The Admin appointments with effect, which protect their subject from
    /// a denial or purge they race (adversarial review 2026-11-12, G1),
    /// whichever canonical order folds first.
    appointments: BTreeMap<RoomOperationId, ScopedRoleGrant>,
    /// The losses the owner voided (ADR 0066 section 7), which a later pass
    /// admits without effect though their voids come after them.
    voided: BTreeSet<RoomOperationId>,
    /// The join guards with effect, which refuse a join they had not seen
    /// whichever canonical order folds first (see [`join_refused_at`]).
    join_guards: BTreeMap<RoomOperationId, ScopedJoinGuard>,
}

/// One effective `SPACE_JOIN_GUARD_SET` as [`join_refused_at`] reads it: its
/// signed time, lockdown, invite generation and causal past.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedJoinGuard {
    created_at_ms: u64,
    lockdown: bool,
    invite_generation: u32,
    past: Arc<BTreeSet<RoomOperationId>>,
}

/// Every effective join guard of `state`: the ones it admitted with effect
/// and the ones the previous pass did (see [`admit_enforcing`]).
fn join_guards(state: &ScopedSpaceState) -> BTreeMap<RoomOperationId, ScopedJoinGuard> {
    let mut guards = state.enforced.join_guards.clone();
    for (id, record) in state
        .admitted
        .iter()
        .filter(|(id, _)| state.is_effective(**id))
    {
        if guards.contains_key(id) {
            continue;
        }
        if let Ok(DecodedRoomScopedControlAction::SpaceJoinGuardSet(set)) =
            decode_room_scoped_control_action(record)
        {
            guards.insert(
                *id,
                ScopedJoinGuard {
                    created_at_ms: record.unsigned.id_body.created_at_ms,
                    lockdown: set.lockdown,
                    invite_generation: set.invite_generation,
                    past: Arc::new(causal_past(state, record)),
                },
            );
        }
    }
    guards
}

impl ScopedEnforcement {
    /// Every revocation this enforcement holds, by operation id.
    #[cfg(test)]
    fn operations(&self) -> BTreeSet<RoomOperationId> {
        let mut operations: BTreeSet<RoomOperationId> = self.denials.keys().copied().collect();
        for role in self.roles.values() {
            operations.extend(role.writes.keys().copied());
            operations.extend(role.deletions.keys().copied());
        }
        operations.extend(self.everyone_writes.keys().copied());
        operations.extend(
            self.override_writes
                .values()
                .flat_map(|writes| writes.keys().copied()),
        );
        operations.extend(self.role_removals.keys().copied());
        operations.extend(self.access_revocations.keys().copied());
        operations.extend(self.transfers.keys().copied());
        operations.extend(self.appointments.keys().copied());
        operations.extend(self.join_guards.keys().copied());
        operations
    }
}

/// Genesis-generation authority state for one Space, folded from an
/// authorization-admitted subset of its scoped operations.
///
/// Non-claims mirror [`authorize_scoped_operation`]: this state carries no
/// writer-lane rollover and no operation beyond genesis generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceState {
    room_id: RoomId,
    genesis: Option<ScopedSpaceGenesis>,
    /// Account to its latest membership incarnation: the genesis operation
    /// for the founder, the accepting `TARGET_INVITE_ACCEPTED` operation for
    /// every other member. An incarnation a denial ended, or an account an
    /// effective ban holds, is no current membership (see
    /// [`ScopedSpaceState::membership`]).
    memberships: BTreeMap<AccountId, RoomOperationId>,
    /// Every effective membership incarnation's founding operation to its
    /// account, ended or not (ADR 0055 owner decision 28).
    incarnations: BTreeMap<RoomOperationId, AccountId>,
    invites: BTreeMap<RoomOperationId, ScopedSpaceInvite>,
    /// Each invite a loss of its issuer left without effect -- a denial or a
    /// revocation outside whose frontier it was signed -- which an acceptance
    /// still judges at its own position: the loss counts there only in its
    /// causal past (ADR 0055 decision 92 as amended 2026-11-12, adversarial
    /// review G2), so the loss voids the invite and no join past it.
    lost_invites: BTreeMap<RoomOperationId, ScopedSpaceInvite>,
    channels: BTreeMap<RoomChannelId, ScopedSpaceChannel>,
    /// Every effective `CHANNEL_ACCESS_GRANTED`, keyed by its own operation
    /// id, revoked or not (ADR 0055 plan slice S34c).
    access_grants: BTreeMap<RoomOperationId, ScopedAccessGrant>,
    /// (channel, account) to every effective member grant there naming one
    /// of the account's incarnations; a live one naming its current
    /// incarnation gives it access there (see
    /// [`ScopedSpaceState::channel_access`]).
    channel_access_grants: BTreeMap<(RoomChannelId, AccountId), BTreeSet<RoomOperationId>>,
    /// Each channel to every effective grant there to a role or to everyone
    /// (ADR 0055 plan slice S34c).
    shared_access_grants: BTreeMap<RoomChannelId, BTreeSet<RoomOperationId>>,
    /// Every effective `CHANNEL_ACCESS_REVOKED`, keyed by its own operation
    /// id (ADR 0055 plan slice S34c): a grant one names is live no more.
    access_revocations: BTreeMap<RoomOperationId, ScopedAccessRevocation>,
    /// Every effective sibling fix of a removed device's past (ADR 0062 R3).
    device_fixes: DeviceFixes,
    /// Every channel creation this fold was handed, by author device, ordered by (signed
    /// time, operation id) (never-brick SP-1): what the creation rate reads, whatever round
    /// admits each one.
    channel_creations: BTreeMap<(AccountId, DeviceId, u32), BTreeSet<(u64, RoomOperationId)>>,
    /// (channel, account, membership incarnation) to the set of that writer
    /// lane's device lanes that have an admitted `OPENED` (ADR 0055 plan
    /// slice S34b, owner decision 31).
    writer_lanes: BTreeMap<(RoomChannelId, AccountId, RoomOperationId), BTreeSet<(DeviceId, u32)>>,
    /// Every admitted channel key epoch of every channel, keyed by its id
    /// (ADR 0055 plan slice S32): an epoch stays once admitted, current or
    /// not, so an object bound to it resolves its epoch.
    channel_key_epochs: BTreeMap<ChannelKeyEpochId, ScopedChannelKeyEpoch>,
    /// Each channel's current epoch: of its admitted epochs, the one with the
    /// highest number, the first one admitted among equal numbers.
    current_channel_key_epochs: BTreeMap<RoomChannelId, ChannelKeyEpochId>,
    /// Every admitted category, active or archived (ADR 0055 plan slice S20).
    categories: BTreeMap<RoomCategoryId, ScopedSpaceCategory>,
    /// Every channel's current placement, once at least one
    /// `CHANNEL_PLACEMENT_SET` has been admitted for it.
    channel_placements: BTreeMap<RoomChannelId, ScopedChannelPlacement>,
    /// The Space's current members-only avatar, once at least one
    /// `SPACE_AVATAR_SET` has been admitted (ADR 0055 plan slice S24a, owner
    /// decision 22). `None` covers both "never set" and "explicitly cleared".
    space_avatar: Option<ScopedSpaceAvatarState>,
    /// 2026-11-29 covers: the Space's banner, from the `SPACE_UPDATED` the
    /// fold applied last that carries one.
    space_banner: Option<ScopedCoverState>,
    /// The Space's current join policy, once at least one
    /// `SPACE_JOIN_POLICY_SET` has been admitted (ADR 0055 plan slice S25a,
    /// owner decision 23). `None` means the implicit `INVITE_ONLY` default
    /// still holds -- see [`ScopedSpaceState::join_policy`].
    join_policy: Option<ScopedSpaceJoinPolicyState>,
    infrastructure: Option<(RoomOperationId, RoomSpaceInfrastructureSetAction)>,
    /// Every admitted `SPACE_HISTORY_POLICY_SET` with effect, keyed by its own
    /// operation id, to the position the fold applied it at and the history
    /// it sets (ADR 0055 plan slice S35): the one applied last is the Space's
    /// policy ([`ScopedSpaceState::history_policy`]), and a join reads the one
    /// applied last of those in its own causal past.
    history_policies: BTreeMap<RoomOperationId, (usize, RoomHistoryEntitlement)>,
    /// Every effective join's `TARGET_INVITE_ACCEPTED` to the history policy
    /// in its causal past (ADR 0055 plan slice S35; see
    /// [`ScopedSpaceState::join_history`]).
    join_histories: BTreeMap<RoomOperationId, RoomHistoryEntitlement>,
    /// The name the fold applied last among the admitted `SPACE_UPDATED`s
    /// with effect (ADR 0055 plan slice S41b): a plain overwrite, `None`
    /// while the genesis name stands (see [`ScopedSpaceState::name`]).
    space_name: Option<RoomName>,
    space_description: Option<hub_core::room_scoped_control::RoomDescription>,
    /// The Space-wide GIPHY rating the fold applied last (test round 1,
    /// GIFs, design slice D2): an unknown code reads as `pg-13`, the
    /// default. It travels in the even `SPACE_UPDATED` extension field 2.
    giphy_rating: Option<hub_core::giphy::GiphyRating>,
    group_links: BTreeMap<
        RoomOperationId,
        (
            AccountId,
            hub_core::room_join_link::RoomJoinLinkCreatedAction,
        ),
    >,
    group_link_revocations: BTreeMap<RoomOperationId, Vec<RoomOperationId>>,
    /// The first admitted `SPACE_ARCHIVED` with effect the fold applied (ADR
    /// 0055 plan slice S41b): the Space is deleted for good once one is.
    archived: Option<RoomOperationId>,
    /// Each channel's pins with effect, live or ended, keyed by the pin's own
    /// operation id (ADR 0055 plan slice S41b).
    pins: BTreeMap<RoomChannelId, BTreeMap<RoomOperationId, ScopedPin>>,
    /// Each channel's current app pins (plan slice S1): the effective
    /// `CHANNEL_APP_SET`s no other current one had seen, keyed by their
    /// conflict key (see [`app_pin_conflict_key`]); the greatest is the
    /// channel's app ([`ScopedSpaceState::channel_app`]).
    channel_app_heads: AppPinHeads,
    /// Every effective pin whose header states no app write, by channel and
    /// operation id, with its signed time: the pin rules' fallback for
    /// records that state no header (the reduction oracle's fixtures).
    channel_app_fallback: AppPinFallback,
    /// Every message create with an admitted tombstone (ADR 0055 plan slice
    /// S21), keyed by the create's own operation id. Deletion is terminal --
    /// nothing in this reducer ever removes an entry once added -- and wins
    /// over every edit of the same message on read (see
    /// [`ScopedSpaceState::is_message_deleted`]), never at admission: an
    /// edit of a deleted message and a second tombstone are both still
    /// admitted (ADR 0055 plan slice S28b; see [`authorize_message_edited`]
    /// and [`authorize_moderation`]), so whether a tombstone folded before
    /// or after them never changes what is admitted.
    deleted_messages: BTreeSet<RoomOperationId>,
    /// Each message create's winning edit (ADR 0055 plan slice S21), keyed
    /// by the create's own operation id: the admitted `MESSAGE_EDITED` with
    /// the greatest `(created_at_ms, operation_id)` -- the G9 display order
    /// -- stored as exactly that pair so [`apply_admitted_message`] can
    /// compare each newly admitted edit against it. Which edit folds last
    /// never decides the winner (ADR 0055 plan slice S28b), so the result is
    /// the same however a fold's operations are split across
    /// [`extend_scoped_space`] calls.
    message_edits: BTreeMap<RoomOperationId, (u64, RoomOperationId)>,
    /// Every admitted `ATTACHMENT` publication's origin (ADR 0055 plan slice
    /// S23, owner decision 21), keyed by its own operation id. Admission
    /// only -- see [`authorize_attachment`]'s doc comment for the exact
    /// boundary between what this reducer decides about an attachment and
    /// what it leaves entirely to the layer that decrypts message payloads.
    attachment_origins: BTreeMap<RoomOperationId, ScopedAttachmentOrigin>,
    /// Every admitted denial with effect: kicks, bans and leaves (ADR 0055
    /// owner decision 28).
    denials: BTreeMap<RoomOperationId, ScopedSpaceDenial>,
    /// Each ban an admitted unban with effect observed, to those unbans: a
    /// ban no unban observed is effective.
    unbans: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    /// Every role whose definition has effect, keyed by role id, with its
    /// writes and deletions (ADR 0055 plan slice S33a, owner decision 30).
    roles: BTreeMap<RoomOperationId, ScopedRoleRecord>,
    /// Every sound whose add has effect, keyed by sound id, with its writes
    /// and removals (soundboard design 2.3).
    sound_records: BTreeMap<RoomOperationId, ScopedSoundRecord>,
    /// Every live sound as its record resolves it, keyed by sound id.
    space_sounds: BTreeMap<RoomOperationId, ScopedSpaceSound>,
    everyone_writes: BTreeMap<RoomOperationId, ScopedPermissionWrite>,
    override_writes: OverrideWrites,
    /// Every role assignment and Admin appointment with effect, keyed by its
    /// own operation id, ended or not.
    role_grants: BTreeMap<RoomOperationId, ScopedRoleGrant>,
    /// Every role unassignment and Admin removal with effect, keyed by its
    /// own operation id.
    role_removals: BTreeMap<RoomOperationId, ScopedRoleRemoval>,
    /// Every ownership handover with effect, keyed by its acceptance's
    /// operation id (ADR 0063).
    transfers: BTreeMap<RoomOperationId, ScopedOwnershipTransfer>,
    /// Every ownership offer with effect, keyed by its own operation id.
    offers: BTreeMap<RoomOperationId, ScopedOwnershipOffer>,
    /// Every ownership offer close with effect: its id, the offer's.
    offer_closes: BTreeMap<RoomOperationId, RoomOperationId>,
    /// What the governance phase enforced ahead of admission in its last
    /// pass (see [`admit_enforcing`]).
    enforced: Arc<ScopedEnforcement>,
    /// Every account's sources of permission and their losses, built from
    /// the governance above on first need (ADR 0055 plan slice S34a).
    losses: LossIndexCache,
    /// Every admitted operation, keyed by ID, retained so a later operation
    /// can resolve a direct dependency or a target-invite/channel-access
    /// reference against the exact evidence that admitted it. Shared behind
    /// an `Arc` (ADR 0055 plan slice S28b) so cloning a state -- where every
    /// [`extend_scoped_space`] starts -- never deep-copies an operation.
    admitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
    /// Every admitted operation that has no effect, and why (ADR 0055 owner
    /// decision 28): causal evidence other operations may name, never read
    /// as having happened.
    ineffective: BTreeMap<RoomOperationId, ScopedRejectReason>,
    rejected: BTreeMap<RoomOperationId, ScopedRejectReason>,
    /// Every loss an effective owner's void names (ADR 0066 section 7).
    voids: BTreeSet<RoomOperationId>,
}

impl ScopedSpaceState {
    /// `chain`'s anchors as this fold reads them (P-SPACE-AUTHZ): its
    /// admitted `OPENED` and `ANCHORED` operations naming one, on every
    /// branch of it.
    #[must_use]
    pub fn chain_anchors(&self, chain: &LaneChainId) -> ChainAnchors {
        chain_anchors(self, chain, None)
    }

    /// The anchors this fold judges the writer-lane operation `operation`
    /// under: those on its own predecessor path, itself included; `None`
    /// for an operation of another scope.
    #[must_use]
    pub fn anchors_of(&self, operation: &SignedRoomScopedOperation) -> Option<ChainAnchors> {
        let chain = LaneChainId::of(operation)?;
        Some(chain_anchors(self, &chain, Some(operation)))
    }

    fn empty(room_id: RoomId) -> Self {
        Self {
            room_id,
            genesis: None,
            memberships: BTreeMap::new(),
            incarnations: BTreeMap::new(),
            invites: BTreeMap::new(),
            lost_invites: BTreeMap::new(),
            channels: BTreeMap::new(),
            access_grants: BTreeMap::new(),
            channel_access_grants: BTreeMap::new(),
            shared_access_grants: BTreeMap::new(),
            access_revocations: BTreeMap::new(),
            device_fixes: DeviceFixes::new(),
            channel_creations: BTreeMap::new(),
            writer_lanes: BTreeMap::new(),
            channel_key_epochs: BTreeMap::new(),
            current_channel_key_epochs: BTreeMap::new(),
            categories: BTreeMap::new(),
            channel_placements: BTreeMap::new(),
            space_avatar: None,
            space_banner: None,
            join_policy: None,
            infrastructure: None,
            history_policies: BTreeMap::new(),
            join_histories: BTreeMap::new(),
            space_name: None,
            space_description: None,
            giphy_rating: None,
            group_links: BTreeMap::new(),
            group_link_revocations: BTreeMap::new(),
            archived: None,
            pins: BTreeMap::new(),
            channel_app_heads: BTreeMap::new(),
            channel_app_fallback: BTreeMap::new(),
            deleted_messages: BTreeSet::new(),
            message_edits: BTreeMap::new(),
            attachment_origins: BTreeMap::new(),
            denials: BTreeMap::new(),
            unbans: BTreeMap::new(),
            roles: BTreeMap::new(),
            sound_records: BTreeMap::new(),
            space_sounds: BTreeMap::new(),
            everyone_writes: BTreeMap::new(),
            override_writes: BTreeMap::new(),
            role_grants: BTreeMap::new(),
            role_removals: BTreeMap::new(),
            transfers: BTreeMap::new(),
            offers: BTreeMap::new(),
            offer_closes: BTreeMap::new(),
            enforced: Arc::default(),
            losses: LossIndexCache::default(),
            admitted: BTreeMap::new(),
            ineffective: BTreeMap::new(),
            rejected: BTreeMap::new(),
            voids: BTreeSet::new(),
        }
    }

    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    /// The Space's owner now (ADR 0055 plan slice S38): its founder, or the
    /// new owner of the latest ownership transfer with effect. `None` before
    /// genesis.
    #[must_use]
    pub fn owner_account_id(&self) -> Option<AccountId> {
        self.ownership_chain(self.transfers.iter())
            .last()
            .map(|link| link.owner)
    }

    /// The Space's chain of ownership over `transfers` (ADR 0055 plan slice
    /// S38): its genesis, then the transfer handing over each link -- the
    /// one of least id, should several.
    fn ownership_chain<'a>(
        &'a self,
        transfers: impl Iterator<Item = (&'a RoomOperationId, &'a ScopedOwnershipTransfer)>,
    ) -> Vec<ScopedOwnership<'a>> {
        let Some(genesis) = self.genesis.as_ref() else {
            return Vec::new();
        };
        let mut handing: BTreeMap<RoomOperationId, (RoomOperationId, &ScopedOwnershipTransfer)> =
            BTreeMap::new();
        for (transfer_id, transfer) in transfers {
            let kept = handing
                .entry(transfer.from)
                .or_insert((*transfer_id, transfer));
            if *transfer_id < kept.0 {
                *kept = (*transfer_id, transfer);
            }
        }
        let mut chain = vec![ScopedOwnership {
            record: genesis.operation_id,
            owner: genesis.founder_account_id,
            membership_operation_id: genesis.operation_id,
            place: None,
        }];
        while let Some((transfer_id, transfer)) =
            chain.last().and_then(|last| handing.remove(&last.record))
        {
            chain.push(ScopedOwnership {
                record: transfer_id,
                owner: transfer.new_owner,
                membership_operation_id: transfer.membership_operation_id,
                place: Some(&transfer.place),
            });
        }
        chain
    }

    /// Every ownership transfer a governance authorization knows of: the
    /// ones admitted so far and, ahead of their own admission, the ones the
    /// previous pass admitted (see [`admit_enforcing`]).
    fn known_transfers(
        &self,
    ) -> impl Iterator<Item = (&RoomOperationId, &ScopedOwnershipTransfer)> {
        let admitted = &self.transfers;
        let enforced = self
            .enforced
            .transfers
            .iter()
            .filter(move |(operation_id, _)| !admitted.contains_key(*operation_id));
        admitted.iter().chain(enforced)
    }

    /// The owner of the chain the previous pass enforced, and the
    /// incarnation it owns the Space under: whom a channel and the content
    /// judge read as the owner, as they read every loss the previous pass
    /// admitted (see [`ScopedLossIndex`]).
    fn enforced_owner(&self) -> Option<(AccountId, RoomOperationId)> {
        self.ownership_chain(self.enforced.transfers.iter())
            .last()
            .map(|link| (link.owner, link.membership_operation_id))
    }

    /// The link of the chain the fold knows through which `operation`'s
    /// author owns the Space at the operation's own position, a Space-scope
    /// one (ADR 0055 plan slice S38): one making it owner that the operation
    /// had seen -- the genesis always -- and that no transfer hands over
    /// without having seen the operation, the operation itself aside.
    fn owned_link(
        &self,
        operation: &SignedRoomScopedOperation,
    ) -> Result<RoomOperationId, Unowned> {
        let body = &operation.unsigned.id_body;
        let chain = self.ownership_chain(self.known_transfers());
        let mut place = None;
        let mut unowned = Unowned::Never;
        for (index, link) in chain.iter().enumerate() {
            if link.owner != body.author_account_id {
                continue;
            }
            let seen = match link.place {
                None => true,
                Some(link_place) => place
                    .get_or_insert_with(|| ScopedSpacePlace::of(self, operation))
                    .has_seen(link_place),
            };
            if !seen {
                continue;
            }
            let kept = chain.get(index + 1).is_none_or(|next| {
                next.record == operation.unsigned.operation_id
                    || next.place.is_some_and(|next| next.has_seen_operation(body))
            });
            if kept {
                return Ok(link.record);
            }
            unowned = Unowned::Lost;
        }
        Err(unowned)
    }

    /// Whether the record at `place` faces `account` as the Space's owner
    /// (ADR 0055 plan slice S38), judged against the chain the fold knows:
    /// `account` owns the latest link the record had seen, or a later one
    /// that had not seen the record -- a record from a chain that never saw
    /// a transfer to its subject meets the new owner all the same (ADR 0055
    /// owner decision 91). No denial races a handover: by causal facts a
    /// lagging or backdated denial is one concurrent with it (security hunt
    /// 2026-11-12, #2).
    fn owner_facing(&self, place: &ScopedSpacePlace, account: AccountId) -> bool {
        let chain = self.ownership_chain(self.known_transfers());
        let seen = chain
            .iter()
            .rposition(|link| {
                link.place
                    .is_none_or(|link_place| place.has_seen(link_place))
            })
            .unwrap_or(0);
        chain
            .iter()
            .enumerate()
            .skip(seen)
            .take_while(|(index, link)| {
                *index == seen
                    || link
                        .place
                        .is_none_or(|link_place| !link_place.has_seen(place))
            })
            .any(|(_, link)| link.owner == account)
    }

    /// The Space's current name (ADR 0055 plan slice S41b): the one the fold
    /// applied last among its `SPACE_UPDATED`s, else its genesis name. `None`
    /// before genesis.
    #[must_use]
    pub fn name(&self) -> Option<&RoomName> {
        let genesis = self.genesis.as_ref()?;
        Some(self.space_name.as_ref().unwrap_or(&genesis.name))
    }

    /// Whether the Space is deleted (ADR 0055 plan slice S41b): its owner
    /// admitted a `SPACE_ARCHIVED`, which nothing undoes.
    #[must_use]
    pub fn is_archived(&self) -> bool {
        self.archived.is_some()
    }

    #[must_use]
    pub fn space_kind(&self) -> Option<hub_core::room_scoped_control::SpaceKind> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.identity.space_kind)
    }
    pub fn description(&self) -> Option<&str> {
        self.space_description.as_ref().map(|text| text.as_str())
    }

    /// The Space's GIPHY content rating (test round 1, GIFs, design slice
    /// D2), `pg-13` when no update set one or the applied code is one this
    /// build does not know.
    #[must_use]
    pub fn giphy_rating(&self) -> hub_core::giphy::GiphyRating {
        self.giphy_rating
            .unwrap_or(hub_core::giphy::GiphyRating::PG_13)
            .effective()
    }
    pub fn default_member_permissions(&self) -> Option<RoomPermissions> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.default_member_permissions)
    }

    #[must_use]
    pub fn genesis_operation_id(&self) -> Option<RoomOperationId> {
        self.genesis.as_ref().map(|genesis| genesis.operation_id)
    }

    /// The account's current membership incarnation: the latest, by time
    /// then id, of its incarnations no kick, ban or leave ended, while no
    /// effective ban holds the account (ADR 0055 owner decision 28; deep
    /// audit 2026-11-12, H1).
    #[must_use]
    pub fn membership(&self, account_id: AccountId) -> Option<RoomOperationId> {
        if self.is_banned(account_id) {
            return None;
        }
        self.incarnations
            .iter()
            .filter(|(founding, account)| {
                **account == account_id && !self.incarnation_ended(**founding)
            })
            .map(|(founding, _)| *founding)
            .max_by_key(|founding| {
                let created_at_ms = self
                    .admitted
                    .get(founding)
                    .map(|operation| operation.unsigned.id_body.created_at_ms);
                (created_at_ms, *founding)
            })
    }

    #[must_use]
    pub fn is_member(&self, account_id: AccountId) -> bool {
        self.membership(account_id).is_some()
    }

    /// Whether the account ever joined the Space by this state: it founded it,
    /// or an acceptance of an invite of it took effect, whether or not a
    /// kick, ban or leave ended that membership since (ADR 0055 plan slice
    /// S37f). One map lookup, for a caller that must tell a removed account
    /// from a stranger without reading the Space's history.
    #[must_use]
    pub fn has_joined(&self, account_id: AccountId) -> bool {
        self.memberships.contains_key(&account_id)
    }

    /// Every current member and its current membership incarnation, in
    /// ascending account order (see [`ScopedSpaceState::membership`]).
    pub fn members(&self) -> impl Iterator<Item = (AccountId, RoomOperationId)> + '_ {
        self.memberships
            .keys()
            .filter_map(|account_id| Some((*account_id, self.membership(*account_id)?)))
    }

    /// Whether an effective ban holds the account: an admitted ban with
    /// effect that no admitted unban with effect observed (ADR 0055 owner
    /// decision 28).
    #[must_use]
    pub fn is_banned(&self, account_id: AccountId) -> bool {
        self.effective_bans(account_id).next().is_some()
    }

    /// Every effective ban of the account, by its operation id: what an
    /// unban of it must name.
    pub fn effective_bans(
        &self,
        account_id: AccountId,
    ) -> impl Iterator<Item = RoomOperationId> + '_ {
        self.denials
            .iter()
            .filter(move |(denial_id, denial)| {
                denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
                    && denial.subject_account_id == account_id
                    && !self.unbans.contains_key(*denial_id)
            })
            .map(|(denial_id, _)| *denial_id)
    }

    /// The admitted denial with effect `denial_operation_id` names, if any.
    #[must_use]
    pub fn denial(&self, denial_operation_id: RoomOperationId) -> Option<&ScopedSpaceDenial> {
        self.denials.get(&denial_operation_id)
    }

    /// Every account the loss `revocation_id` takes something from (ADR 0055
    /// plan slice S34a, owner decision 33): the subject of a denial, of an
    /// unassignment's assignment and of an Admin removal's appointment, and
    /// every holder of a role a deletion or a mask reduction took from; for a
    /// channel access revocation (plan slice S34c) the subject of a member
    /// grant, every holder of a role grant's role, and every account that
    /// was ever a member for a grant to everyone -- never the owner, who reads
    /// every channel whatever a grant says.
    /// Empty for an operation that is no loss with effect.
    #[must_use]
    pub fn loss_subjects(&self, revocation_id: RoomOperationId) -> BTreeSet<AccountId> {
        self.loss_index()
            .accounts
            .keys()
            .copied()
            .filter(|account| !self.loss_incarnations(revocation_id, *account).is_empty())
            .collect()
    }

    /// The membership incarnations of `subject_account_id` whose standing
    /// the loss `revocation_id` takes (ADR 0055 plan slice S34a): the ones a
    /// denial ends -- for a ban in force, also every incarnation no denial
    /// ended -- or the incarnations of the role and Admin grants a role or
    /// Admin loss takes, or those a revoked channel access grant gave access
    /// (plan slice S34c). A channel's record of the loss lists the
    /// subject's writer lanes of these incarnations there (plan slice S34b),
    /// beside its channel-authority chains. Empty when the loss takes nothing from the subject.
    #[must_use]
    pub fn loss_incarnations(
        &self,
        revocation_id: RoomOperationId,
        subject_account_id: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        if self
            .enforced_owner()
            .is_some_and(|(owner, _)| owner == subject_account_id)
        {
            return BTreeSet::new();
        }
        let index = self.loss_index();
        let Some(account) = index.accounts.get(&subject_account_id) else {
            return BTreeSet::new();
        };
        let mut incarnations = account.taken_incarnations(revocation_id);
        if index
            .everyone_losses
            .iter()
            .any(|loss| loss.revocation_id == revocation_id)
        {
            incarnations.extend(account.incarnations.keys().copied());
        }
        for ((_, target), layer) in &index.overrides {
            if !layer
                .losses
                .iter()
                .any(|loss| loss.revocation_id == revocation_id)
            {
                continue;
            }
            match target {
                RoomPermissionOverrideTarget::Everyone => {
                    incarnations.extend(account.incarnations.keys().copied())
                }
                RoomPermissionOverrideTarget::Role { role_id } => incarnations.extend(
                    account
                        .grants
                        .values()
                        .filter(|grant| grant.role_id == Some(*role_id))
                        .map(|grant| grant.membership_operation_id),
                ),
                RoomPermissionOverrideTarget::Unknown { .. } => {}
            }
        }
        incarnations
    }

    /// Every account's sources of permission and their losses, as the fold
    /// knows them (see [`ScopedLossIndex`]), built on first need.
    fn loss_index(&self) -> &ScopedLossIndex {
        self.losses.get_or_build(self)
    }

    /// The account's current permission mask (ADR 0055 plan slice S33a,
    /// owner decision 30): every assignable bit for the owner and for a
    /// system Admin, and for any other current member
    /// [`ScopedSpaceGenesis::default_member_permissions`] united with the
    /// masks of the roles it holds ([`ScopedSpaceState::member_roles`]);
    /// `None` for a non-member, a removed or banned account, or before
    /// genesis.
    #[must_use]
    pub fn permission_of(&self, account_id: AccountId) -> Option<RoomPermissions> {
        let genesis = self.genesis.as_ref()?;
        if !self.is_member(account_id) {
            return None;
        }
        if self.owner_account_id() == Some(account_id) || self.is_admin(account_id) {
            return Some(RoomPermissions::ALL_ASSIGNABLE);
        }
        let mut held = permission_pair(&self.everyone_writes, genesis.default_member_permissions).0;
        for role_id in self.member_roles(account_id) {
            if let Some(role) = self.role(role_id) {
                held = held.union(role.permissions);
            }
        }
        Some(held)
    }

    pub fn channel_permissions(
        &self,
        account: AccountId,
        channel: RoomChannelId,
    ) -> Option<RoomPermissions> {
        self.channel_type(channel)?;
        let mut mask = self.permission_of(account)?;
        if self.owner_account_id() == Some(account) || self.is_admin(account) {
            return Some(mask);
        }
        if let Some(layer) =
            self.channel_permission_override(channel, RoomPermissionOverrideTarget::Everyone)
        {
            mask = mask.difference(layer.deny).union(layer.allow);
        }
        let (mut allow, mut deny) = (RoomPermissions::NONE, RoomPermissions::NONE);
        for role_id in self.member_roles(account) {
            if let Some(layer) = self.channel_permission_override(
                channel,
                RoomPermissionOverrideTarget::Role { role_id },
            ) {
                allow = allow.union(layer.allow);
                deny = deny.union(layer.deny);
            }
        }
        Some(mask.difference(deny).union(allow))
    }

    /// Whether the account is a system Admin (ADR 0055 plan slice S33a,
    /// owner decision 30): a current member with an Admin appointment of its
    /// current membership incarnation that no Admin removal ended. The owner
    /// is a class of its own, never an Admin. An Admin reads every channel's
    /// retained history; plan slice S34 grants it channels without an access
    /// grant.
    #[must_use]
    pub fn is_admin(&self, account_id: AccountId) -> bool {
        let Some(membership) = self.membership(account_id) else {
            return false;
        };
        self.role_grants.values().any(|grant| {
            grant.role_id.is_none()
                && grant.account_id == account_id
                && grant.membership_operation_id == membership
                && !self.grant_removed(grant)
        })
    }

    /// Every role the account holds, by role id (ADR 0055 plan slice S33a,
    /// owner decision 30): each one assigned to its current membership
    /// incarnation by an assignment no unassignment ended, and not deleted.
    /// Empty for a non-member.
    #[must_use]
    pub fn member_roles(&self, account_id: AccountId) -> BTreeSet<RoomOperationId> {
        let Some(membership) = self.membership(account_id) else {
            return BTreeSet::new();
        };
        self.role_grants
            .values()
            .filter(|grant| {
                grant.account_id == account_id
                    && grant.membership_operation_id == membership
                    && !self.grant_removed(grant)
            })
            .filter_map(|grant| grant.role_id)
            .filter(|role_id| {
                self.roles
                    .get(role_id)
                    .is_some_and(|role| role.deletions.is_empty())
            })
            .collect()
    }

    /// One role as it stands (ADR 0055 plan slice S33a, owner decision 30):
    /// `None` for an id no definition with effect founded, and for a deleted
    /// role.
    #[must_use]
    pub fn role(&self, role_id: RoomOperationId) -> Option<ScopedSpaceRole> {
        let role = self.roles.get(&role_id)?;
        if !role.deletions.is_empty() {
            return None;
        }
        let writes: Vec<(RoomOperationId, &ScopedRoleWrite)> = role
            .writes
            .iter()
            .map(|(operation_id, write)| (*operation_id, write))
            .collect();
        let frontier = role_frontier(&writes);
        let (_, namer) = frontier
            .iter()
            .max_by_key(|(operation_id, write)| (write.created_at_ms, *operation_id))?;
        Some(ScopedSpaceRole {
            role_id,
            name: namer.name.clone(),
            permissions: frontier_mask(&writes),
            color: namer.color,
            badge: namer.badge.clone(),
            hoist: namer.hoist,
        })
    }

    /// Every role that stands, in ascending role id order (see
    /// [`ScopedSpaceState::role`]).
    pub fn roles(&self) -> impl Iterator<Item = ScopedSpaceRole> + '_ {
        self.roles.keys().filter_map(|role_id| self.role(*role_id))
    }

    /// The live sound `sound_id` of the Space's pack (soundboard design
    /// 2.3): its add has effect and no removal of it does.
    #[must_use]
    pub fn space_sound(&self, sound_id: RoomOperationId) -> Option<&ScopedSpaceSound> {
        self.space_sounds.get(&sound_id)
    }

    /// Every live sound of the Space's pack, ascending by id.
    pub fn space_sounds(&self) -> impl Iterator<Item = &ScopedSpaceSound> + '_ {
        self.space_sounds.values()
    }

    /// The sounds a call plays: the [`SPACE_SOUND_PACK_MAX`] live ones with
    /// the lowest ids.
    ///
    /// [`SPACE_SOUND_PACK_MAX`]: hub_core::limits::SPACE_SOUND_PACK_MAX
    pub fn playable_space_sounds(&self) -> impl Iterator<Item = &ScopedSpaceSound> + '_ {
        self.space_sounds()
            .take(hub_core::limits::SPACE_SOUND_PACK_MAX)
    }

    /// Every assignment of `role_id` to the account's current membership
    /// incarnation that no unassignment ended, by operation id (ADR 0055
    /// plan slice S33b): each is what an unassignment of the role from the
    /// account names. Empty for a non-member, and for a role that does not
    /// stand (see [`ScopedSpaceState::role`]), which nobody holds.
    #[must_use]
    pub fn role_assignments(
        &self,
        account_id: AccountId,
        role_id: RoomOperationId,
    ) -> BTreeSet<RoomOperationId> {
        let stands = self
            .roles
            .get(&role_id)
            .is_some_and(|role| role.deletions.is_empty());
        if !stands {
            return BTreeSet::new();
        }
        self.current_grants(account_id, Some(role_id))
    }

    /// Every Admin appointment of the account's current membership
    /// incarnation that no Admin removal ended, by operation id (ADR 0055
    /// plan slice S33b): each is what a removal of the account's Admin
    /// standing names. Empty exactly when [`ScopedSpaceState::is_admin`] is
    /// false.
    #[must_use]
    pub fn admin_appointments(&self, account_id: AccountId) -> BTreeSet<RoomOperationId> {
        self.current_grants(account_id, None)
    }

    /// Every grant of `role_id` -- an Admin appointment for `None` -- to the
    /// account's current membership incarnation that no removal ended.
    fn current_grants(
        &self,
        account_id: AccountId,
        role_id: Option<RoomOperationId>,
    ) -> BTreeSet<RoomOperationId> {
        let Some(membership) = self.membership(account_id) else {
            return BTreeSet::new();
        };
        self.role_grants
            .iter()
            .filter(|(_, grant)| {
                grant.role_id == role_id
                    && grant.account_id == account_id
                    && grant.membership_operation_id == membership
                    && !self.grant_removed(grant)
            })
            .map(|(grant_id, _)| *grant_id)
            .collect()
    }

    /// Whether an admitted role unassignment or Admin removal with effect
    /// ended `grant`.
    fn grant_removed(&self, grant: &ScopedRoleGrant) -> bool {
        self.role_removals
            .values()
            .any(|removal| removal.ends(grant))
    }

    /// The role `role_id` as a governance authorization knows it, once its
    /// definition is admitted with effect: its writes and deletions admitted
    /// so far and, ahead of their own admission, the ones the previous pass
    /// admitted (see [`admit_enforcing`]).
    fn known_role(&self, role_id: RoomOperationId) -> Option<ScopedRoleRecord> {
        let mut role = self.roles.get(&role_id)?.clone();
        if let Some(enforced) = self.enforced.roles.get(&role_id) {
            for (operation_id, write) in &enforced.writes {
                role.writes
                    .entry(*operation_id)
                    .or_insert_with(|| write.clone());
            }
            for (operation_id, place) in &enforced.deletions {
                role.deletions
                    .entry(*operation_id)
                    .or_insert_with(|| place.clone());
            }
        }
        Some(role)
    }

    /// Every role unassignment and Admin removal a governance authorization
    /// knows of: the ones admitted so far and, ahead of their own admission,
    /// the ones the previous pass admitted (see [`admit_enforcing`]).
    fn known_removals(&self) -> impl Iterator<Item = (&RoomOperationId, &ScopedRoleRemoval)> {
        let admitted = &self.role_removals;
        let enforced = self
            .enforced
            .role_removals
            .iter()
            .filter(move |(operation_id, _)| !admitted.contains_key(*operation_id));
        admitted.iter().chain(enforced)
    }

    /// What a later pass of [`admit_enforcing`] enforces of this state.
    fn enforcement(&self) -> ScopedEnforcement {
        // A voided loss is enforced by no later pass (ADR 0066 section 7).
        fn kept<V: Clone>(
            map: &BTreeMap<RoomOperationId, V>,
            voids: &BTreeSet<RoomOperationId>,
        ) -> BTreeMap<RoomOperationId, V> {
            map.iter()
                .filter(|(id, _)| !voids.contains(*id))
                .map(|(id, value)| (*id, value.clone()))
                .collect()
        }
        let mut roles = role_changes(&self.roles);
        for role in roles.values_mut() {
            role.writes.retain(|id, _| !self.voids.contains(id));
            role.deletions.retain(|id, _| !self.voids.contains(id));
        }
        ScopedEnforcement {
            denials: kept(&self.denials, &self.voids),
            roles,
            everyone_writes: kept(&self.everyone_writes, &self.voids),
            override_writes: self
                .override_writes
                .iter()
                .map(|(key, writes)| (*key, kept(writes, &self.voids)))
                .collect(),
            role_removals: kept(&self.role_removals, &self.voids),
            access_revocations: kept(&self.access_revocations, &self.voids),
            transfers: self.transfers.clone(),
            device_fixes: self.device_fixes.clone(),
            appointments: self
                .role_grants
                .iter()
                .filter(|(_, grant)| grant.role_id.is_none())
                .map(|(id, grant)| (*id, grant.clone()))
                .collect(),
            voided: self.voids.clone(),
            join_guards: join_guards(self)
                .into_iter()
                .filter(|(id, _)| self.is_effective(*id))
                .collect(),
        }
    }

    /// Whether `operation`, a loss, is one the owner voided (ADR 0066
    /// section 7): its void is folded already, or a pass before saw it.
    fn voided(&self, operation: &SignedRoomScopedOperation) -> bool {
        let id = operation.unsigned.operation_id;
        (self.voids.contains(&id) || self.enforced.voided.contains(&id))
            && decode_room_scoped_control_action(operation)
                .is_ok_and(|action| crate::governance::subject::is_voidable(&action))
    }

    /// Test-only: the revocations the fold's last enforcement pass enforced
    /// whose enforcement differs from the records admitted with effect, in either
    /// direction -- only ever there when [`admit_enforcing`]'s passes ended without
    /// settling (difference 3 of the `governance` module: mutual losses are
    /// ranked there, settled by passes here). The fold judged operations
    /// against them all the same.
    #[cfg(test)]
    pub(crate) fn unsettled_revocations(&self) -> BTreeSet<RoomOperationId> {
        let admitted = self.enforcement().operations();
        self.enforced
            .operations()
            .symmetric_difference(&admitted)
            .copied()
            .collect()
    }

    #[must_use]
    pub fn invite(&self, invite_operation_id: RoomOperationId) -> Option<&ScopedSpaceInvite> {
        self.invites.get(&invite_operation_id)
    }

    #[must_use]
    pub fn channel(&self, channel_id: RoomChannelId) -> Option<&ScopedSpaceChannel> {
        self.channels.get(&channel_id)
    }

    /// The channel's type (plan milestone M12): the one its `CHANNEL_CREATED`
    /// names, for good. `None` for an unknown channel.
    #[must_use]
    pub fn channel_type(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channels
            .get(&channel_id)
            .map(|channel| channel.channel_type)
    }

    /// The channel's current app pin (plan slice S1): the admitted
    /// `CHANNEL_APP_SET` with effect the conflict order makes current, and
    /// its record.
    #[must_use]
    pub fn channel_app(
        &self,
        channel_id: RoomChannelId,
    ) -> Option<(RoomOperationId, &RoomChannelAppSetAction)> {
        self.channel_app_heads
            .get(&channel_id)
            .and_then(|heads| heads.last_key_value())
            .map(|(_, (operation_id, app))| (*operation_id, app))
    }

    /// Whether the channel is deleted (ADR 0055 plan slice S41b): a
    /// `CHANNEL_ARCHIVED` of it is admitted, which nothing undoes. False for
    /// an unknown channel.
    #[must_use]
    pub fn is_channel_archived(&self, channel_id: RoomChannelId) -> bool {
        self.channels
            .get(&channel_id)
            .is_some_and(|channel| channel.archived.is_some())
    }

    /// How the account may take part in the voice channel now (plan
    /// milestone M12, ADR 0055 owner decisions 30 and 32; see "Voice
    /// channels" in the module documentation): `Speak` when it reads and
    /// writes the channel and holds `join_voice` and `speak`, `Listen` when it
    /// reads the channel and holds `join_voice` but lacks read-write access or
    /// `speak`. The owner and an effective Admin read and write every channel and hold
    /// every bit, so they always speak. `None` for a text or unknown channel,
    /// for a deleted channel or Space (ADR 0055 plan slice S41b), for an
    /// account that does not read the channel (a non-member, a removed or
    /// banned account, a member a private channel leaves out) and for one
    /// without `join_voice`. An app room's live session reuses this rule
    /// (plan slice S1): `VOICE || APP`.
    #[must_use]
    pub fn voice_standing(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<ScopedVoiceStanding> {
        if !matches!(
            self.channel_type(channel_id)?,
            RoomChannelType::VOICE | RoomChannelType::APP
        ) || self.is_archived()
            || self.is_channel_archived(channel_id)
        {
            return None;
        }
        let access = self.channel_access(account_id, channel_id)?;
        let permissions = self.permission_of(account_id)?;
        if !permissions.contains(RoomPermissions::JOIN_VOICE) {
            return None;
        }
        let speaks = access == RoomChannelAccessMode::READ_WRITE
            && permissions.contains(RoomPermissions::SPEAK);
        if speaks {
            Some(ScopedVoiceStanding::Speak)
        } else {
            Some(ScopedVoiceStanding::Listen)
        }
    }

    /// Whether the account's typing signals in the channel count now (plan
    /// slice S44d): the channel is a text channel, neither it nor its Space
    /// is deleted, and the account reads and writes it now
    /// ([`ScopedSpaceState::channel_access`]) -- the owner and an effective
    /// Admin always, a member through any read-write source reaching it.
    /// False for a voice or unknown channel, a read-only reader, and an
    /// account that does not read the channel at all (a non-member, a removed
    /// or banned account, a member a private channel leaves out).
    #[must_use]
    pub fn typing_standing(&self, account_id: AccountId, channel_id: RoomChannelId) -> bool {
        if self.channel_type(channel_id) != Some(RoomChannelType::TEXT)
            || self.is_archived()
            || self.is_channel_archived(channel_id)
        {
            return false;
        }
        self.channel_access(account_id, channel_id) == Some(RoomChannelAccessMode::READ_WRITE)
    }

    /// The membership incarnation the account writes under in the channel
    /// now (ADR 0055 plan slices S34b, S34c and S34d, owner decisions 31 and
    /// 32): its current membership incarnation, while it holds access there
    /// through any source [`ScopedSpaceState::channel_access`] counts -- the
    /// owner, the Admin class, a member grant, a role grant or a grant to
    /// everyone -- the writer lane its next content goes to, and the
    /// incarnation a key sealed to it names. `None` for a non-member, a
    /// removed or banned account, and a member without access there. A
    /// removed or banned account's lanes stay -- their cut prefixes still
    /// stand -- but none of them is current.
    #[must_use]
    pub fn channel_lane_basis(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.channel_access(account_id, channel_id)?;
        self.membership(account_id)
    }

    /// Every live access grant of the channel -- one with effect that no
    /// revocation with effect names -- by its own operation id, with its
    /// grantee and mode (ADR 0055 plan slice S34d): the channel's access list,
    /// what a revocation names and what a second grant to the same grantee
    /// would duplicate. Empty for an unknown channel.
    #[must_use]
    pub fn live_access_grants(
        &self,
        channel_id: RoomChannelId,
    ) -> BTreeMap<RoomOperationId, (RoomChannelAccessGrantee, RoomChannelAccessMode)> {
        self.access_grants
            .iter()
            .filter(|(grant_id, grant)| {
                grant.channel_id == channel_id && self.grant_live(**grant_id)
            })
            .map(|(grant_id, grant)| (*grant_id, (grant.grantee, grant.mode)))
            .collect()
    }

    /// How the account may use the channel now (ADR 0055 plan slice S34c,
    /// owner decision 32): `READ_WRITE` for the owner and an effective
    /// Admin, and for any other current member the strongest mode of the
    /// live grants there that reach it -- a member grant naming its current
    /// membership incarnation, a role grant naming a role it holds, a grant
    /// to everyone. `None` for a non-member, a removed or banned account, an
    /// unknown channel and a member none of them reaches.
    #[must_use]
    pub fn channel_access(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<RoomChannelAccessMode> {
        if !self.channels.contains_key(&channel_id) {
            return None;
        }
        let membership = self.membership(account_id)?;
        if self.owner_account_id() == Some(account_id) || self.is_admin(account_id) {
            return Some(RoomChannelAccessMode::READ_WRITE);
        }
        let roles = self.member_roles(account_id);
        let member_grants = self
            .channel_access_grants
            .get(&(channel_id, account_id))
            .into_iter()
            .flatten();
        let shared_grants = self
            .shared_access_grants
            .get(&channel_id)
            .into_iter()
            .flatten();
        let mut level = AccessLevel::None;
        for grant_id in member_grants.chain(shared_grants) {
            let Some(grant) = self.access_grants.get(grant_id) else {
                continue;
            };
            let reaches = match grant.grantee {
                RoomChannelAccessGrantee::Member {
                    membership_operation_id,
                    ..
                } => membership_operation_id == membership,
                RoomChannelAccessGrantee::Role { role_id } => roles.contains(&role_id),
                RoomChannelAccessGrantee::Everyone => true,
            };
            if reaches && self.grant_live(*grant_id) {
                level = level.max(AccessLevel::of(grant.mode));
            }
        }
        level.mode()
    }

    /// How much of the channel's history the account reads now (ADR 0055
    /// plan slice S35; see "History entitlement" in the module
    /// documentation): all of it for the owner and an effective Admin, and
    /// for any other current member the most any live source
    /// [`ScopedSpaceState::channel_access`] counts gives it -- a member or
    /// role grant its own `history`, a grant to everyone the member's join
    /// history ([`ScopedSpaceState::join_history`]) and never more than that
    /// grant's own `history`. `ALL_RETAINED` from any source reads everything;
    /// of `FROM_GRANT` sources the earliest anchor shows most. `None` exactly
    /// when `channel_access` is.
    #[must_use]
    pub fn channel_history(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<ScopedChannelHistory> {
        if !self.channels.contains_key(&channel_id) {
            return None;
        }
        let membership = self.membership(account_id)?;
        if self.owner_account_id() == Some(account_id) || self.is_admin(account_id) {
            return Some(ScopedChannelHistory::AllRetained);
        }
        let roles = self.member_roles(account_id);
        let member_grants = self
            .channel_access_grants
            .get(&(channel_id, account_id))
            .into_iter()
            .flatten();
        let shared_grants = self
            .shared_access_grants
            .get(&channel_id)
            .into_iter()
            .flatten();
        let mut earliest: Option<ScopedHistoryAnchor> = None;
        for grant_id in member_grants.chain(shared_grants) {
            let Some(grant) = self.access_grants.get(grant_id) else {
                continue;
            };
            let reaches = match grant.grantee {
                RoomChannelAccessGrantee::Member {
                    membership_operation_id,
                    ..
                } => membership_operation_id == membership,
                RoomChannelAccessGrantee::Role { role_id } => roles.contains(&role_id),
                RoomChannelAccessGrantee::Everyone => true,
            };
            if !reaches || !self.grant_live(*grant_id) {
                continue;
            }
            let granted = (grant.history == RoomHistoryEntitlement::FROM_GRANT)
                .then(|| self.history_anchor(*grant_id));
            // Of an open channel's two anchors, the later one: the member
            // reads what both its join and the grant give it.
            let anchor = if grant.grantee == RoomChannelAccessGrantee::Everyone {
                let joined = self.join_history(membership);
                let joined = (joined == Some(RoomHistoryEntitlement::FROM_GRANT))
                    .then(|| self.history_anchor(membership));
                joined.max(granted)
            } else {
                granted
            };
            let Some(anchor) = anchor else {
                return Some(ScopedChannelHistory::AllRetained);
            };
            earliest = Some(earliest.map_or(anchor, |current| current.min(anchor)));
        }
        earliest.map(ScopedChannelHistory::FromAnchor)
    }

    /// `operation_id`'s anchor: its own signed creation time, or -- failing
    /// closed for an operation the fold does not hold, which an effective
    /// grant or incarnation never is -- the latest time there is.
    fn history_anchor(&self, operation_id: RoomOperationId) -> ScopedHistoryAnchor {
        let created_at_ms = match self.admitted.get(&operation_id) {
            Some(operation) => operation.unsigned.id_body.created_at_ms,
            None => u64::MAX,
        };
        ScopedHistoryAnchor {
            created_at_ms,
            operation_id,
        }
    }

    /// Every current member with access to the channel now (ADR 0055 plan
    /// slice S34c; see [`ScopedSpaceState::channel_access`]), in ascending
    /// account order: the accounts whose devices may hold its keys.
    #[must_use]
    pub fn channel_readers(&self, channel_id: RoomChannelId) -> BTreeSet<AccountId> {
        self.members()
            .map(|(account_id, _)| account_id)
            .filter(|account_id| self.channel_access(*account_id, channel_id).is_some())
            .collect()
    }

    /// Whether the channel is private now (ADR 0055 plan slice S34c, owner
    /// decision 32): it exists and no live grant to everyone stands in it, so
    /// only its access list, the owner and the Admin class read it.
    #[must_use]
    pub fn is_private(&self, channel_id: RoomChannelId) -> bool {
        let open = self
            .shared_access_grants
            .get(&channel_id)
            .into_iter()
            .flatten()
            .filter(|grant_id| self.grant_live(**grant_id))
            .filter_map(|grant_id| self.access_grants.get(grant_id))
            .any(|grant| grant.grantee == RoomChannelAccessGrantee::Everyone);
        self.channels.contains_key(&channel_id) && !open
    }

    /// Whether no admitted revocation with effect names the grant
    /// `grant_id` (ADR 0055 plan slice S34c).
    fn grant_live(&self, grant_id: RoomOperationId) -> bool {
        !self
            .access_revocations
            .values()
            .any(|revocation| revocation.grant_operation_id == grant_id)
    }

    /// Every channel access revocation a governance authorization knows of:
    /// the ones admitted so far and, ahead of their own admission, the ones
    /// the previous pass admitted (see [`admit_enforcing`]).
    fn known_access_revocations(
        &self,
    ) -> impl Iterator<Item = (&RoomOperationId, &ScopedAccessRevocation)> {
        let admitted = &self.access_revocations;
        let enforced = self
            .enforced
            .access_revocations
            .iter()
            .filter(move |(operation_id, _)| !admitted.contains_key(*operation_id));
        admitted.iter().chain(enforced)
    }

    /// Every access grant with effect to `grantee` in `channel_id`, revoked
    /// or not (ADR 0055 plan slice S34c).
    fn grants_to(
        &self,
        channel_id: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
    ) -> impl Iterator<Item = RoomOperationId> + '_ {
        let grants = match grantee {
            RoomChannelAccessGrantee::Member { account_id, .. } => {
                self.channel_access_grants.get(&(channel_id, account_id))
            }
            RoomChannelAccessGrantee::Role { .. } | RoomChannelAccessGrantee::Everyone => {
                self.shared_access_grants.get(&channel_id)
            }
        };
        grants
            .into_iter()
            .flatten()
            .copied()
            .filter(move |grant_id| {
                self.access_grants
                    .get(grant_id)
                    .is_some_and(|grant| grant.channel_id == channel_id && grant.grantee == grantee)
            })
    }

    /// Whether an admitted denial with effect ended the incarnation
    /// `founding` founded.
    fn incarnation_ended(&self, founding: RoomOperationId) -> bool {
        self.denials
            .values()
            .any(|denial| denial.ended.contains(&founding))
    }

    /// Every denial of `account_id` a governance authorization enforces: the
    /// ones admitted so far and, ahead of their own admission, the ones the
    /// previous pass admitted (see [`admit_enforcing`]).
    fn denials_of(&self, account_id: AccountId) -> Vec<(RoomOperationId, &ScopedSpaceDenial)> {
        let mut denials: BTreeMap<RoomOperationId, &ScopedSpaceDenial> = BTreeMap::new();
        for (denial_id, denial) in self.enforced.denials.iter().chain(&self.denials) {
            if denial.subject_account_id == account_id {
                denials.insert(*denial_id, denial);
            }
        }
        denials.into_iter().collect()
    }

    /// Whether `account_id` ever held an effective membership incarnation.
    #[must_use]
    pub fn ever_member(&self, account_id: AccountId) -> bool {
        self.incarnations
            .values()
            .any(|account| *account == account_id)
    }

    /// The devices with an admitted `OPENED` in the account's writer lane
    /// of its membership incarnation `membership_operation_id` in the
    /// channel (ADR 0055 plan slice S34b, owner decision 31).
    #[must_use]
    pub fn writer_lane_devices(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership_operation_id: RoomOperationId,
    ) -> Option<&BTreeSet<(DeviceId, u32)>> {
        self.writer_lanes
            .get(&(channel_id, account_id, membership_operation_id))
    }

    /// The channel's current epoch, if one has been announced and admitted
    /// yet: of its admitted epochs, the one with the highest number, and
    /// among equal numbers the first one admitted (ADR 0055 plan slice S32;
    /// see "Channel key epochs" in the module documentation). Every new
    /// object is encrypted under it.
    #[must_use]
    pub fn channel_key_epoch(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelKeyEpoch> {
        let epoch_id = self.current_channel_key_epochs.get(&channel_id)?;
        self.channel_key_epochs.get(epoch_id)
    }

    /// One admitted epoch of `channel_id` by its id, current or not (ADR
    /// 0055 plan slice S32): the epoch an object bound to `epoch_id` was
    /// encrypted under. `None` for an epoch not admitted (yet), and for one
    /// of another channel.
    #[must_use]
    pub fn channel_key_epoch_by_id(
        &self,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<&ScopedChannelKeyEpoch> {
        self.channel_key_epochs
            .get(&epoch_id)
            .filter(|epoch| epoch.epoch_id_body.channel_id == channel_id)
    }

    /// How `epoch_id` stands for content of `channel_id` binding it (ADR
    /// 0055 plan slices S32 and S46d): `Admit` for an admitted epoch of the
    /// channel, current or not; `Reject(ChannelKeyEpochMismatch)` for
    /// another channel's; `NoEffect(IneffectiveReference)` when only an
    /// announcement without effect announced it; and `Pending` while no
    /// announcement of it is admitted at all.
    #[must_use]
    pub fn channel_key_epoch_verdict(
        &self,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> ScopedAuthorization {
        match channel_key_epoch_standing(self, channel_id, epoch_id) {
            Ok(_) => ScopedAuthorization::Admit,
            Err(verdict) => verdict,
        }
    }

    /// Whether `membership` founds a membership incarnation of `account_id`,
    /// ended or not, with effect or without (ADR 0055 plan slices S34b and
    /// S46d): what a writer lane of the account names.
    #[must_use]
    pub fn founds_incarnation(&self, membership: RoomOperationId, account_id: AccountId) -> bool {
        is_incarnation_of(self, membership, account_id)
    }

    /// Every admitted epoch of `channel_id`, current or not, in ascending
    /// epoch id order (ADR 0055 plan slice S34d): the channel's retained
    /// history, which the owner and every Admin read, so an Admin
    /// appointment seals each of them.
    pub fn channel_key_epochs(
        &self,
        channel_id: RoomChannelId,
    ) -> impl Iterator<Item = &ScopedChannelKeyEpoch> + '_ {
        self.channel_key_epochs
            .values()
            .filter(move |epoch| epoch.epoch_id_body.channel_id == channel_id)
    }

    /// One category's current record, active or archived. `None` covers
    /// both "never admitted" and "not yet folded" uniformly -- the same
    /// contract [`ScopedSpaceState::channel`] already has for a channel id.
    #[must_use]
    pub fn category(&self, category_id: RoomCategoryId) -> Option<&ScopedSpaceCategory> {
        self.categories.get(&category_id)
    }

    /// Every admitted category, active and archived alike, in ascending id
    /// order. Unlike the other accessors on this type this is a bulk
    /// listing rather than a point lookup: a category sidebar fundamentally
    /// needs to enumerate every category to render, not look one up by an
    /// id it already has (the way a channel or an invite is always reached
    /// through some other reference first). Filtering archived categories
    /// out of what a UI displays is the caller's job, exactly as filtering
    /// an unresolved [`ScopedChannelPlacement::category_id`] to
    /// "uncategorised" is.
    pub fn categories(&self) -> impl Iterator<Item = (RoomCategoryId, &ScopedSpaceCategory)> {
        self.categories.iter().map(|(id, category)| (*id, category))
    }

    /// A channel's current placement, if at least one `CHANNEL_PLACEMENT_SET`
    /// has been admitted for it. `None` means "never placed", which the read
    /// side treats the same as an explicit uncategorised placement at
    /// whatever default order it chooses -- this reducer does not invent an
    /// implicit placement for a channel that has never received one.
    #[must_use]
    pub fn channel_placement(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelPlacement> {
        self.channel_placements.get(&channel_id)
    }

    /// The Space's current members-only avatar, if at least one
    /// `SPACE_AVATAR_SET` has been admitted (ADR 0055 plan slice S24a, owner
    /// decision 22). `None` covers "never set", "not yet folded" and
    /// "explicitly cleared" uniformly -- the same contract every other point
    /// accessor on this type already has (see
    /// [`ScopedSpaceState::channel`]'s doc comment).
    #[must_use]
    pub fn space_avatar(&self) -> Option<&ScopedSpaceAvatarState> {
        self.space_avatar.as_ref()
    }

    /// 2026-11-29 covers: the Space's current banner, `None` for none.
    #[must_use]
    pub fn space_banner(&self) -> Option<&ScopedCoverState> {
        self.space_banner.as_ref()
    }

    /// The relay pin selected by canonical governance order.
    #[must_use]
    pub fn infrastructure(&self) -> Option<&RoomSpaceInfrastructureSetAction> {
        self.infrastructure.as_ref().map(|(_, value)| value)
    }

    /// The Space's current join policy (ADR 0055 plan slice S25a, owner
    /// decision 23): `INVITE_ONLY` until at least one `SPACE_JOIN_POLICY_SET`
    /// has been admitted -- a Space is invite-only until its owner opens it
    /// -- then whichever policy [`reduce_scoped_space`]'s canonical
    /// operation order last applied. Unlike every point accessor above (see
    /// [`ScopedSpaceState::channel`]'s doc comment), this never returns an
    /// absence: a join policy is always well-defined, even before genesis.
    #[must_use]
    pub fn join_policy(&self) -> RoomScopedJoinPolicy {
        self.join_policy
            .as_ref()
            .map_or(RoomScopedJoinPolicy::INVITE_ONLY, |state| state.policy)
    }

    /// The exact `SPACE_JOIN_POLICY_SET` operation id that set the Space's
    /// current join policy, if at least one has been admitted (ADR 0055 plan
    /// slice S25a, owner decision 23). `None` means the policy is still the
    /// implicit `INVITE_ONLY` default [`ScopedSpaceState::join_policy`]
    /// returns for a Space no such operation has ever touched.
    #[must_use]
    pub fn join_policy_operation_id(&self) -> Option<RoomOperationId> {
        self.join_policy.as_ref().map(|state| state.operation_id)
    }

    /// The history a member joining now reads (ADR 0055 plan slice S35):
    /// `ALL_RETAINED` -- comparable chat apps show a new member the history
    /// -- until a `SPACE_HISTORY_POLICY_SET` is admitted, then whichever one
    /// the fold applied last, the plain overwrite
    /// [`ScopedSpaceState::join_policy`] follows. A join already admitted
    /// reads the policy in its own causal past instead
    /// ([`ScopedSpaceState::join_history`]); one that follows every setting
    /// reads this one.
    #[must_use]
    pub fn history_policy(&self) -> RoomHistoryEntitlement {
        match self.latest_history_policy() {
            Some((_, history)) => history,
            None => RoomHistoryEntitlement::ALL_RETAINED,
        }
    }

    /// The exact `SPACE_HISTORY_POLICY_SET` operation id that set
    /// [`ScopedSpaceState::history_policy`], once one is admitted with effect
    /// (ADR 0055 plan slice S35).
    #[must_use]
    pub fn history_policy_operation_id(&self) -> Option<RoomOperationId> {
        self.latest_history_policy()
            .map(|(operation_id, _)| operation_id)
    }

    /// The setting the fold applied last, with the history it sets.
    fn latest_history_policy(&self) -> Option<(RoomOperationId, RoomHistoryEntitlement)> {
        self.history_policies
            .iter()
            .max_by_key(|(_, (applied, _))| *applied)
            .map(|(operation_id, (_, history))| (*operation_id, *history))
    }

    /// The history the membership incarnation `membership_operation_id`
    /// founds a reader of an open channel with (ADR 0055 plan slice S35):
    /// `ALL_RETAINED` for the owner's genesis, and for a join the Space's
    /// history policy in its acceptance's causal past, which a rejoin reads
    /// afresh. `None` for an operation that founds no effective incarnation.
    #[must_use]
    pub fn join_history(
        &self,
        membership_operation_id: RoomOperationId,
    ) -> Option<RoomHistoryEntitlement> {
        if self.genesis_operation_id() == Some(membership_operation_id) {
            return Some(RoomHistoryEntitlement::ALL_RETAINED);
        }
        self.join_histories.get(&membership_operation_id).copied()
    }

    /// Whether the message this create founded has an admitted tombstone
    /// (ADR 0055 plan slice S21). `create_operation_id` is the
    /// `MESSAGE_CREATED` operation's own id, the same key
    /// [`ScopedSpaceState::message_edit`] uses -- a read side that already
    /// holds a message's create id can check both with no extra lookup.
    /// Delete beats edit unconditionally: once this is `true`, the message
    /// reads as deleted regardless of what `message_edit` returns for the
    /// same id.
    #[must_use]
    pub fn is_message_deleted(&self, create_operation_id: RoomOperationId) -> bool {
        self.deleted_messages.contains(&create_operation_id)
    }

    /// The winning admitted `MESSAGE_EDITED` operation id for the message
    /// this create founded, if any (ADR 0055 plan slice S21): the edit with
    /// the greatest `(created_at_ms, operation_id)`, the same G9 order the
    /// read side lists messages in, whatever order the edits folded in (plan
    /// slice S28b). `None` covers both "never edited" and "not yet folded",
    /// the same contract every other point accessor on this type already
    /// has (see [`ScopedSpaceState::channel`]'s doc comment). Meaningless
    /// once [`ScopedSpaceState::is_message_deleted`] is `true` for the same
    /// id -- the caller checks deletion first.
    #[must_use]
    pub fn message_edit(&self, create_operation_id: RoomOperationId) -> Option<RoomOperationId> {
        self.message_edits
            .get(&create_operation_id)
            .map(|(_, operation_id)| *operation_id)
    }

    /// Every live pin of the channel, as (pin operation id, pinned message
    /// create) in ascending pin order (ADR 0055 plan slice S41b): each pin
    /// with effect no unpin with effect names. The message create is never
    /// resolved here; the read side shows the pins whose messages it can
    /// show. Empty for an unknown channel.
    pub fn live_pins(
        &self,
        channel_id: RoomChannelId,
    ) -> impl Iterator<Item = (RoomOperationId, RoomOperationId)> + '_ {
        self.pins
            .get(&channel_id)
            .into_iter()
            .flatten()
            .filter(|(_, pin)| pin.unpins.is_empty())
            .map(|(pin_id, pin)| (*pin_id, pin.message_create_operation_id))
    }

    /// Whether `operation_id` is an admitted `ATTACHMENT` publication, and if
    /// so, the exact channel and writer scope it was admitted in (ADR 0055
    /// plan slice S23, owner decision 21). `None` covers both "never
    /// admitted" and "not yet folded", the same contract every other point
    /// accessor on this type already has (see
    /// [`ScopedSpaceState::channel`]'s doc comment).
    ///
    /// This is the entire admission fact this reducer records for an
    /// attachment. Whether some message's encrypted reference actually binds
    /// this exact origin in its own channel, whether that message (or its
    /// reference) is still live, and whether the attachment is still
    /// referenced by any live message at all are questions this accessor
    /// cannot answer and does not try to -- see [`authorize_attachment`]'s
    /// doc comment for why, and for where those questions are answered
    /// instead.
    #[must_use]
    pub fn attachment_origin(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<ScopedAttachmentOrigin> {
        self.attachment_origins.get(&operation_id).copied()
    }

    /// Whether `operation_id` is admitted, with effect or without (see
    /// [`ScopedSpaceState::is_effective`]): admitted operations are stored
    /// and relayed as causal evidence either way.
    #[must_use]
    pub fn is_admitted(&self, operation_id: RoomOperationId) -> bool {
        self.admitted.contains_key(&operation_id)
    }

    /// Whether `operation_id` is admitted with effect (ADR 0055 owner
    /// decision 28): an operation a denial took the permission from, or one
    /// resting on such an operation, is admitted without effect and never
    /// shown.
    #[must_use]
    pub fn is_effective(&self, operation_id: RoomOperationId) -> bool {
        self.admitted.contains_key(&operation_id) && !self.ineffective.contains_key(&operation_id)
    }

    /// Why an admitted operation has no effect, if it has none.
    #[must_use]
    pub fn ineffective_reason(&self, operation_id: RoomOperationId) -> Option<&ScopedRejectReason> {
        self.ineffective.get(&operation_id)
    }

    #[must_use]
    pub fn rejection_reason(&self, operation_id: RoomOperationId) -> Option<&ScopedRejectReason> {
        self.rejected.get(&operation_id)
    }
}

/// Error from [`reduce_scoped_space`] or [`extend_scoped_space`] itself,
/// before any per-operation authorization runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedSpaceError {
    #[error("scoped space operation count {actual} exceeds the maximum of {limit}")]
    OperationLimit { actual: usize, limit: usize },
    #[error("scoped space operation belongs to a different room than requested")]
    WrongRoom,
}

/// A reduction that can be continued (ADR 0055 plan slice S28b): the folded
/// [`ScopedSpaceState`] plus every folded operation it could not admit,
/// pending or rejected, which [`extend_scoped_space`] retries alongside the
/// operations it adds exactly as a full fold of the larger set would. The
/// state is shared behind an `Arc`, so a caller caching reductions hands the
/// same state to every reader without copying it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceReduction {
    state: Arc<ScopedSpaceState>,
    unadmitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
}

impl ScopedSpaceReduction {
    /// The folded state, shared: cloning the `Arc` is the whole cost of
    /// handing it to another reader.
    #[must_use]
    pub fn state(&self) -> &Arc<ScopedSpaceState> {
        &self.state
    }

    /// Whether this reduction folded `operation_id`, admitted or not.
    #[must_use]
    pub fn contains(&self, operation_id: RoomOperationId) -> bool {
        self.state.admitted.contains_key(&operation_id)
            || self.unadmitted.contains_key(&operation_id)
    }

    /// How many distinct operations this reduction folded, admitted or not.
    #[must_use]
    pub fn operation_count(&self) -> usize {
        self.state.admitted.len() + self.unadmitted.len()
    }

    fn into_state(self) -> ScopedSpaceState {
        Arc::unwrap_or_clone(self.state)
    }
}

/// Folds an unordered, structurally valid, signature-verified set of scoped
/// operations for `room_id` into a [`ScopedSpaceState`]. Deterministic and
/// permutation-invariant: see the module documentation.
pub fn reduce_scoped_space(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceState, ScopedSpaceError> {
    reduce_scoped_space_extensible(room_id, operations).map(ScopedSpaceReduction::into_state)
}

/// [`reduce_scoped_space`], returned as a [`ScopedSpaceReduction`] that
/// [`extend_scoped_space`] can continue (ADR 0055 plan slice S28b).
pub fn reduce_scoped_space_extensible(
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceReduction, ScopedSpaceError> {
    if operations.len() > MAX_SCOPED_SPACE_OPERATIONS {
        return Err(ScopedSpaceError::OperationLimit {
            actual: operations.len(),
            limit: MAX_SCOPED_SPACE_OPERATIONS,
        });
    }
    let mut candidates = BTreeMap::new();
    for operation in operations {
        if operation.unsigned.id_body.scope.room_id != room_id {
            return Err(ScopedSpaceError::WrongRoom);
        }
        candidates
            .entry(operation.unsigned.operation_id)
            .or_insert_with(|| Arc::new(operation.clone()));
    }
    Ok(fold_to_fixed_point(
        ScopedSpaceState::empty(room_id),
        candidates,
    ))
}

/// Continues `previous` with `delta` (ADR 0055 plan slice S28b). The result
/// equals [`reduce_scoped_space_extensible`] over every operation `previous`
/// folded plus `delta`, but only `delta` and the operations `previous` could
/// not admit are evaluated: nothing `previous` admitted is authorized or
/// applied again, and the final rejection pass is redone over whatever is
/// still unadmitted.
///
/// `Ok(None)` means an extension would not be exact and the caller must
/// fold the whole set instead: some `delta` operation is not message-kind
/// (`MESSAGE`, `MODERATION`, `WRITER_LANE_CONTROL`) or is already admitted
/// in `previous`, or `previous` holds an unadmitted operation that is not
/// message-kind. With no governance operation arriving or still waiting,
/// phase one of a full fold would reproduce `previous`'s governance exactly
/// (see "Two phases" in the module documentation), so an extension only
/// continues phase two: message-kind admission depends only on that final
/// governance and on which operations are admitted, and admitting one
/// message-kind operation never blocks another, so evaluating only the
/// unadmitted and new operations reaches the same fixed point a full fold
/// does. Governance folds give no such guarantee (several are plain
/// overwrites decided by canonical order), which is why a governance
/// operation, arriving or waiting, always takes the full fold.
///
/// Fails exactly as [`reduce_scoped_space`] would over the combined set: a
/// `delta` operation from another room, or more than
/// [`MAX_SCOPED_SPACE_OPERATIONS`] distinct operations in total.
///
/// The continued state starts as a copy of `previous`'s, whose cost grows
/// with everything `previous` holds.
pub fn extend_scoped_space(
    previous: &ScopedSpaceReduction,
    delta: &[SignedRoomScopedOperation],
) -> Result<Option<ScopedSpaceReduction>, ScopedSpaceError> {
    if !extends_exactly(previous, delta)? {
        return Ok(None);
    }
    continue_fold(previous.clone(), delta).map(Some)
}

/// Whether extending `previous` by `delta` is exact (see
/// [`extend_scoped_space`]); a `delta` operation from another room fails.
fn extends_exactly(
    previous: &ScopedSpaceReduction,
    delta: &[SignedRoomScopedOperation],
) -> Result<bool, ScopedSpaceError> {
    let room_id = previous.state.room_id;
    if delta
        .iter()
        .any(|operation| operation.unsigned.id_body.scope.room_id != room_id)
    {
        return Err(ScopedSpaceError::WrongRoom);
    }
    let governance_waiting = previous
        .unadmitted
        .values()
        .any(|operation| !is_message_kind(operation));
    let inexact_delta = delta.iter().any(|operation| {
        !is_message_kind(operation) || previous.state.is_admitted(operation.unsigned.operation_id)
    });
    Ok(!governance_waiting && !inexact_delta)
}

/// Continues `previous`'s second phase with `delta`, once
/// [`extends_exactly`] allowed it. The state is taken over when nothing else
/// shares it and copied otherwise; either way its losses index carries over
/// (see [`LossIndexCache::carried`]), since no governance changes.
fn continue_fold(
    previous: ScopedSpaceReduction,
    delta: &[SignedRoomScopedOperation],
) -> Result<ScopedSpaceReduction, ScopedSpaceError> {
    let ScopedSpaceReduction {
        state,
        unadmitted: mut candidates,
    } = previous;
    for operation in delta {
        candidates
            .entry(operation.unsigned.operation_id)
            .or_insert_with(|| Arc::new(operation.clone()));
    }
    let total = state.admitted.len() + candidates.len();
    if total > MAX_SCOPED_SPACE_OPERATIONS {
        return Err(ScopedSpaceError::OperationLimit {
            actual: total,
            limit: MAX_SCOPED_SPACE_OPERATIONS,
        });
    }
    let losses = state.losses.carried();
    let mut state = Arc::unwrap_or_clone(state);
    state.losses = losses;
    state.rejected.clear();
    Ok(fold_to_fixed_point(state, candidates))
}

/// Whether `operation` has one of the three message-kind operation kinds,
/// whose folds are independent of the order they are applied in (see the
/// module documentation): the kinds [`fold_to_fixed_point`]'s second phase
/// folds, and the only kinds [`extend_scoped_space`] folds incrementally.
fn is_message_kind(operation: &SignedRoomScopedOperation) -> bool {
    let kind = operation.unsigned.id_body.operation_kind;
    // A kind a newer build added is judged with the lane content it sits in.
    !kind.is_known()
        || matches!(
            kind,
            RoomOperationKind::MESSAGE
                | RoomOperationKind::MODERATION
                | RoomOperationKind::WRITER_LANE_CONTROL
        )
}

/// The two-phase fold [`reduce_scoped_space_extensible`] and
/// [`extend_scoped_space`] share (see "Two phases" in the module
/// documentation): the governance operations in `unadmitted` are admitted
/// into `state` first, by [`admit_enforcing`], then the message-kind ones
/// against the governance that leaves, by [`admit_to_fixed_point`];
/// whatever is still unadmitted is then settled against the final state
/// ([`settle_unadmitted`]). An extension hands this no governance operation,
/// so for it only the second phase does anything.
fn fold_to_fixed_point(
    mut state: ScopedSpaceState,
    unadmitted: BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) -> ScopedSpaceReduction {
    let (mut content, mut governance): (BTreeMap<_, _>, BTreeMap<_, _>) = unadmitted
        .into_iter()
        .partition(|(_, operation)| is_message_kind(operation));
    note_channel_creations(&mut state, &governance);
    admit_enforcing(&mut state, &mut governance);
    admit_to_fixed_point(&mut state, &mut content);
    let mut unadmitted = governance;
    unadmitted.append(&mut content);
    settle_unadmitted(&mut state, &unadmitted);

    ScopedSpaceReduction {
        state: Arc::new(state),
        unadmitted,
    }
}

/// Evaluates every operation a fold left unadmitted once more against its
/// final state and records each permanent rejection.
/// Never-brick SP-1: records every channel creation among `operations` by
/// its author device. The evaluator reads every present creation of a
/// device, whatever its arrival, so every fold -- the two-phase one and any
/// single fixed point over the same operations -- notes every one it was
/// handed before any round admits them; otherwise the creation rate
/// ([`hub_core::limits::ROOM_CHANNEL_CREATION_BURST`]) would read a
/// different set, and the state a different bookkeeping, by fold.
fn note_channel_creations(
    state: &mut ScopedSpaceState,
    operations: &BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) {
    for (operation_id, operation) in operations {
        if matches!(
            decode_room_scoped_control_action(operation),
            Ok(DecodedRoomScopedControlAction::ChannelCreated(_))
        ) {
            let body = &operation.unsigned.id_body;
            state
                .channel_creations
                .entry((
                    body.author_account_id,
                    body.author_device_id,
                    body.author_device_generation,
                ))
                .or_default()
                .insert((body.created_at_ms, *operation_id));
        }
    }
}

fn settle_unadmitted(
    state: &mut ScopedSpaceState,
    unadmitted: &BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) {
    for (operation_id, operation) in unadmitted {
        match authorize_scoped_operation(state, operation) {
            ScopedAuthorization::Reject(reason) => {
                state.rejected.insert(*operation_id, reason);
            }
            ScopedAuthorization::Pending { .. }
            | ScopedAuthorization::Admit
            | ScopedAuthorization::NoEffect(_) => {}
        }
    }
}

/// Bound on the passes [`admit_enforcing`] takes. A Space with no denial,
/// role update or deletion, role or Admin removal, channel access revocation
/// or device loss takes one pass, and one whose revocations' authors never
/// lose their own standing to another revocation two or three; more are
/// needed only when they do, and a set of such revocations that never
/// settles stops here, deterministically.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ENFORCEMENT_PASSES: usize = 8;

/// The governance phase of [`fold_to_fixed_point`] (see "Denials", "Roles
/// and the Admin class", "Losses in channels" and "Channel access" in the
/// module documentation): [`admit_to_fixed_point`] from `state`, pass after
/// pass, each pass enforcing from its start every denial, role update, role deletion, role or Admin removal, channel access
/// revocation and device loss the previous pass admitted with effect, so an
/// operation canonical order folds before a concurrent denial of its author,
/// or a concurrent revocation of a permission or an access it uses, is still
/// judged against it. The phase ends with the first pass that admits exactly
/// what it enforced, or would repeat an earlier pass's enforcement, or
/// reaches [`MAX_ENFORCEMENT_PASSES`]; that pass is the phase's result.
/// Every pass folds the same operations from the same state in the same
/// canonical order, so the result depends only on the operation set.
fn admit_enforcing(
    state: &mut ScopedSpaceState,
    unadmitted: &mut BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) {
    if unadmitted.is_empty() {
        return;
    }
    let base = state.clone();
    let mut enforcement = (*base.enforced).clone();
    let mut passes: Vec<ScopedEnforcement> = Vec::new();
    loop {
        let mut attempt = base.clone();
        attempt.enforced = Arc::new(enforcement.clone());
        let mut remaining = unadmitted.clone();
        admit_to_fixed_point(&mut attempt, &mut remaining);
        let admitted = attempt.enforcement();
        passes.push(enforcement);
        if passes.contains(&admitted) || passes.len() == MAX_ENFORCEMENT_PASSES {
            *state = attempt;
            *unadmitted = remaining;
            return;
        }
        enforcement = admitted;
    }
}

/// What of `roles` a later pass of [`admit_enforcing`] enforces ahead of
/// admission (ADR 0055 plan slice S33a): each role's updates and deletions,
/// leaving out its definition, which every operation naming the role, or
/// using a grant of it, finds admitted already.
fn role_changes(
    roles: &BTreeMap<RoomOperationId, ScopedRoleRecord>,
) -> BTreeMap<RoomOperationId, ScopedRoleRecord> {
    roles
        .iter()
        .filter_map(|(role_id, role)| {
            let mut changes = role.clone();
            changes.writes.remove(role_id);
            let changed = !changes.writes.is_empty() || !changes.deletions.is_empty();
            changed.then_some((*role_id, changes))
        })
        .collect()
}

/// One phase of [`fold_to_fixed_point`], or one pass of [`admit_enforcing`]:
/// `unadmitted` is evaluated against `state` in canonical order
/// ([`canonical_operation_order`]), round after round, until a full round
/// admits nothing new; every operation admitted, with effect or without,
/// leaves `unadmitted` and is applied to `state`. An operation that is not
/// yet admittable (Pending or even a currently-Reject-worthy ordering
/// artifact, such as a channel creation evaluated before its Space genesis)
/// is simply retried next round, so a decision only ever hardens once the
/// state stops changing.
fn admit_to_fixed_point(
    state: &mut ScopedSpaceState,
    unadmitted: &mut BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) {
    let order = canonical_operation_order(unadmitted);
    loop {
        let mut progressed = false;
        for operation_id in &order {
            let Some(operation) = unadmitted.get(operation_id) else {
                continue;
            };
            let ineffective = match authorize_scoped_operation(state, operation) {
                ScopedAuthorization::Admit => None,
                ScopedAuthorization::NoEffect(reason) => Some(reason),
                ScopedAuthorization::Pending { .. } | ScopedAuthorization::Reject(_) => continue,
            };
            if let Some(operation) = unadmitted.remove(operation_id) {
                match ineffective {
                    None => apply_admitted_operation(state, operation),
                    Some(reason) => apply_ineffective_operation(state, operation, reason),
                }
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
}

/// A topological order over `previous_operation_id`/`causal_parents` edges
/// restricted to operations present in `by_id`, tie-broken by operation ID.
/// This depends only on the operation *set*, never on `by_id`'s iteration or
/// the caller's original input order, which is what makes
/// [`reduce_scoped_space`]'s fixed point permutation-invariant. An edge to an
/// operation outside `by_id` is simply ignored: that operation is already
/// admitted (by the first phase, or in the reduction [`extend_scoped_space`]
/// continues), absent, or folded by the other phase, which a direct
/// dependency may never legitimately name (see
/// [`validate_governance_dependencies`] and [`validate_direct_dependencies`]).
/// A cycle (malformed or adversarial input; unreachable through validly
/// signed chains) leaves its members out of the topological prefix; they are
/// appended afterwards in ID order so every operation is still scheduled
/// exactly once.
fn canonical_operation_order(
    by_id: &BTreeMap<RoomOperationId, Arc<SignedRoomScopedOperation>>,
) -> Vec<RoomOperationId> {
    let mut in_degree: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = BTreeMap::new();
    for operation_id in by_id.keys() {
        in_degree.insert(*operation_id, 0);
    }
    for (operation_id, operation) in by_id {
        let body = &operation.unsigned.id_body;
        let mut dependencies = body.causal_parents.as_slice().to_vec();
        if let Some(previous) = body.previous_operation_id {
            dependencies.push(previous);
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        for dependency in dependencies {
            if by_id.contains_key(&dependency) {
                if let Some(degree) = in_degree.get_mut(operation_id) {
                    *degree += 1;
                }
                dependents
                    .entry(dependency)
                    .or_default()
                    .push(*operation_id);
            }
        }
    }

    let mut ready: BTreeSet<RoomOperationId> = in_degree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(operation_id, _)| *operation_id)
        .collect();
    let mut ordered: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut order = Vec::with_capacity(by_id.len());
    while let Some(next) = ready.iter().next().copied() {
        ready.remove(&next);
        ordered.insert(next);
        order.push(next);
        if let Some(children) = dependents.get(&next) {
            for child in children {
                if let Some(degree) = in_degree.get_mut(child) {
                    *degree = degree.saturating_sub(1);
                    if *degree == 0 {
                        ready.insert(*child);
                    }
                }
            }
        }
    }
    if order.len() != by_id.len() {
        for operation_id in by_id.keys() {
            if !ordered.contains(operation_id) {
                order.push(*operation_id);
            }
        }
    }
    order
}

/// The pure per-operation decision [`reduce_scoped_space`] is built from.
/// Never mutates or authenticates anything: signature and historical-manifest
/// verification remain the caller's responsibility.
pub fn authorize_scoped_operation(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    if body.scope.room_id != state.room_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::WrongRoom);
    }
    // ADR 0062 R4: never dated before a parent it names, beyond the future-dated slack.
    let floor = body
        .created_at_ms
        .saturating_add(crate::governance::FUTURE_DATED_MS);
    let dated_before_parent = body
        .causal_parents
        .as_slice()
        .iter()
        .filter_map(|parent| state.admitted.get(parent))
        .any(|parent| parent.unsigned.id_body.created_at_ms > floor);
    if dated_before_parent {
        return ScopedAuthorization::Reject(ScopedRejectReason::ClockBeforeParent);
    }
    match body.operation_kind {
        RoomOperationKind::GOVERNANCE => match authorize_governance(state, operation) {
            ScopedAuthorization::Admit => {
                match device_past(state, operation).unwrap_or(ScopedAuthorization::Admit) {
                    // ADR 0066 section 7: a loss the owner voided takes nothing.
                    ScopedAuthorization::Admit if state.voided(operation) => {
                        ScopedAuthorization::NoEffect(ScopedRejectReason::LossVoided)
                    }
                    verdict => verdict,
                }
            }
            verdict => verdict,
        },
        RoomOperationKind::WRITER_LANE_CONTROL => authorize_writer_lane_control(state, operation),
        RoomOperationKind::MESSAGE => authorize_message(state, operation),
        RoomOperationKind::MODERATION => authorize_moderation(state, operation),
        // P-FORWARD-COMPAT: a writer-lane operation of a kind a newer build added is kept at
        // its lane position, as the content index keeps it.
        kind if !kind.is_known() => authorize_unknown_content(state, operation),
        _ => ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
}

/// P-FORWARD-COMPAT (note 17, section 2.4): a writer-lane operation whose kind, publication
/// kind, object kind or a critical field a newer build added. It is well formed as far as this
/// build can read it, so it is admitted at its lane position with nothing to apply: the lane
/// chain stays whole and every later operation of the lane is judged as usual. It needs only
/// lane standing (the content index's `ContentNeed::Lane`); outside a writer lane it is refused.
fn authorize_unknown_content(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    match content_standing(state, operation) {
        Ok(_) => ScopedAuthorization::Admit,
        Err(verdict) => verdict,
    }
}

/// ADR 0062 R3: how the fixes of a removed author device's past judge a
/// governance operation that would otherwise be admitted with effect:
/// `None` while no fix of its device is known -- admitted so far or by the
/// previous pass -- or one keeps it. A fix keeps, in the Space scope, the
/// device's operations in its own causal past; in a channel's scope, the top
/// it names there and what that top rests on. Never pending.
fn device_past(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Option<ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    // ADR 0063 F7: a title record is its account's, which no removal takes.
    if matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::DevicePastFixed(_)
            | DecodedRoomScopedControlAction::OwnershipOffered(_)
            | DecodedRoomScopedControlAction::OwnershipAccepted(_))
    ) {
        return None;
    }
    let device = space_chain(body);
    let fixes: BTreeMap<RoomOperationId, &ScopedDeviceFix> = state
        .device_fixes
        .get(&device)
        .into_iter()
        .chain(state.enforced.device_fixes.get(&device))
        .flat_map(|fixes| fixes.iter().map(|(id, fix)| (*id, fix)))
        // GOV-02: a fix the owner voided cuts nothing.
        .filter(|(id, _)| !state.voids.contains(id) && !state.enforced.voided.contains(id))
        .collect();
    if fixes.is_empty() {
        return None;
    }
    let cut = ScopedAuthorization::NoEffect(ScopedRejectReason::DeviceRevoked);
    let Ok(scope_id) = hub_core::room_scope::derive_room_scope_id(&body.scope) else {
        return Some(cut);
    };
    let operation_id = operation.unsigned.operation_id;
    let kept = fixes
        .values()
        .filter(|fix| !fix.past_fixes.iter().any(|seen| fixes.contains_key(seen)))
        .any(|fix| {
            fix.tops.get(&scope_id).is_some_and(|top| {
                let mut current = state.admitted.get(top);
                while let Some(at) = current {
                    if at.unsigned.operation_id == operation_id {
                        return true;
                    }
                    if at.unsigned.id_body.author_seq <= body.author_seq {
                        return false;
                    }
                    current = at
                        .unsigned
                        .id_body
                        .previous_operation_id
                        .and_then(|previous| state.admitted.get(&previous));
                }
                *top == operation_id
            })
        });
    (!kept).then_some(cut)
}

fn authorize_governance(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if let Err(verdict) = validate_governance_dependencies(state, operation) {
        return verdict;
    }
    let decoded = match decode_room_scoped_control_action(operation) {
        Ok(decoded) => decoded,
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    // ADR 0066 section 7: a loss is never dated before its author's own
    // previous record on its chain.
    let body = &operation.unsigned.id_body;
    if crate::governance::subject::is_clock_bounded(&decoded)
        && body
            .previous_operation_id
            .and_then(|previous| state.admitted.get(&previous))
            .is_some_and(|previous| previous.unsigned.id_body.created_at_ms > body.created_at_ms)
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::ClockBeforeParent);
    }
    // Review G2: nor before, beyond the slack, any record it names or the
    // grant it removes; never-brick SP-1: nor is a channel creation.
    if (crate::governance::subject::is_clock_bounded(&decoded)
        || matches!(decoded, DecodedRoomScopedControlAction::ChannelCreated(_)))
        && governance_named(operation, &decoded)
            .into_iter()
            .any(|named| {
                state.admitted.get(&named).is_some_and(|named| {
                    named.unsigned.id_body.created_at_ms
                        > body
                            .created_at_ms
                            .saturating_add(crate::governance::FUTURE_DATED_MS)
                })
            })
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::ClockBeforeParent);
    }
    if let Some(genesis) = &state.genesis
        && let Some(restriction) = genesis.identity.group_restriction(operation, &decoded)
    {
        let authority = require_permission(
            state,
            operation,
            RoomPermissions::NONE,
            ScopedRejectReason::RolePermissionDenied,
        );
        return if authority == ScopedAuthorization::Admit {
            ScopedAuthorization::NoEffect(restriction.into())
        } else {
            authority
        };
    }
    if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        && group_approval_required_at(state, operation)
        && matches!(
            decoded,
            DecodedRoomScopedControlAction::TargetInviteCreated(_)
                | DecodedRoomScopedControlAction::JoinLinkCreated(_)
        )
    {
        let permission = require_permission(
            state,
            operation,
            RoomPermissions::INVITE,
            ScopedRejectReason::InvitePermissionDenied,
        );
        if permission != ScopedAuthorization::Admit {
            return permission;
        }
        if state.owned_link(operation).is_err() && !author_is_admin(state, operation) {
            return ScopedAuthorization::NoEffect(ScopedRejectReason::GroupApprovalRequired);
        }
    }
    match decoded {
        DecodedRoomScopedControlAction::LossVoided(void) => {
            let Some(target) = state.admitted.get(&void.loss_operation_id) else {
                return ScopedAuthorization::Pending {
                    missing: vec![(operation.unsigned.id_body.scope, void.loss_operation_id)],
                };
            };
            // Hostile audit GV-1: a void lives in its loss's own scope.
            if !decode_room_scoped_control_action(target)
                .is_ok_and(|action| crate::governance::subject::is_voidable(&action))
                || target.unsigned.id_body.scope.channel_id
                    != operation.unsigned.id_body.scope.channel_id
            {
                return ScopedAuthorization::Reject(ScopedRejectReason::LossNotVoidable);
            }
            if let Err(unowned) = state.owned_link(operation) {
                return not_owner(unowned, ScopedRejectReason::LossVoidNotOwner);
            }
            ScopedAuthorization::Admit
        }
        DecodedRoomScopedControlAction::DevicePastFixed(_) => {
            if validate_device_past_fixed_context(operation).is_err() {
                return ScopedAuthorization::Reject(ScopedRejectReason::InvalidDevicePastFix);
            }
            // H1, N3: a fix authored by a device a validly bound fix fixes
            // -- a removed device -- has no effect.
            let author = space_chain(&operation.unsigned.id_body);
            let author_removed = state.admitted.values().any(|other| {
                other.unsigned.operation_id != operation.unsigned.operation_id
                    && matches!(
                        decode_room_scoped_control_action(other),
                        Ok(DecodedRoomScopedControlAction::DevicePastFixed(fix))
                            if (fix.subject_account_id, fix.device_id, fix.device_generation)
                                == author
                    )
                    && validate_device_past_fixed_context(other).is_ok()
            });
            if author_removed {
                return ScopedAuthorization::NoEffect(ScopedRejectReason::DeviceRevoked);
            }
            // Space red team #2: the evaluator's per-device bound, over the causal past.
            let Ok(DecodedRoomScopedControlAction::DevicePastFixed(own)) =
                decode_room_scoped_control_action(operation)
            else {
                return ScopedAuthorization::Reject(ScopedRejectReason::InvalidDevicePastFix);
            };
            let subject = (own.subject_account_id, own.device_id, own.device_generation);
            let past = causal_past(state, operation);
            let lower = state
                .admitted
                .values()
                .filter(|other| {
                    past.contains(&other.unsigned.operation_id)
                        && matches!(
                            decode_room_scoped_control_action(other),
                            Ok(DecodedRoomScopedControlAction::DevicePastFixed(fix))
                                if (fix.subject_account_id, fix.device_id, fix.device_generation)
                                    == subject
                        )
                        && validate_device_past_fixed_context(other).is_ok()
                })
                .count();
            if lower >= hub_core::limits::ROOM_DEVICE_PAST_FIXES_PER_DEVICE {
                ScopedAuthorization::NoEffect(ScopedRejectReason::DevicePastFixesFull)
            } else {
                ScopedAuthorization::Admit
            }
        }
        DecodedRoomScopedControlAction::SpaceCreated(_) => {
            authorize_space_created(state, operation)
        }
        DecodedRoomScopedControlAction::ChannelCreated(_) => {
            authorize_channel_created(state, operation)
        }
        DecodedRoomScopedControlAction::TargetInviteCreated(_) => {
            authorize_target_invite_created(state, operation)
        }
        DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
            repeated_invite_response(state, operation, action.invite_operation_id)
                .unwrap_or_else(|| authorize_target_invite_accepted(state, operation, &action))
        }
        DecodedRoomScopedControlAction::TargetInviteCancelled(action) => {
            repeated_invite_response(state, operation, action.invite_operation_id)
                .unwrap_or_else(|| authorize_target_invite_cancelled(state, operation, &action))
        }
        DecodedRoomScopedControlAction::ChannelAccessGranted(action) => {
            authorize_channel_access_granted(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelKeyEpoch(action) => {
            authorize_channel_key_epoch(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryCreated(action) => {
            authorize_category_created(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryUpdated(action) => {
            authorize_category_updated(state, operation, &action)
        }
        DecodedRoomScopedControlAction::CategoryArchived(action) => {
            authorize_category_archived(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelPlacementSet(action) => {
            authorize_channel_placement_set(state, operation, &action)
        }
        DecodedRoomScopedControlAction::SpaceAvatarSet(_) => {
            authorize_space_avatar_set(state, operation)
        }
        DecodedRoomScopedControlAction::SpaceJoinPolicySet(_) => {
            authorize_space_join_policy_set(state, operation)
        }
        DecodedRoomScopedControlAction::SpaceInfrastructureSet(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_SPACE,
            ScopedRejectReason::SpaceInfrastructurePermissionDenied,
        ),
        DecodedRoomScopedControlAction::Denial(action) => {
            authorize_denial(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ObservedUnban(action) => {
            authorize_observed_unban(state, operation, &action)
        }
        DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(action) => {
            require_grant(state, operation, action.permissions)
        }
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(action) => {
            // As an access grant to a role: the channel record's causal
            // past is the channel's, never the Space role's definition.
            if let RoomPermissionOverrideTarget::Role { role_id } = action.target
                && let Err(verdict) = granted_role_standing(state, operation, role_id)
            {
                return verdict;
            }
            let authority = require_channel_permission(
                state,
                operation,
                RoomPermissions::MANAGE_ROLES,
                ScopedRejectReason::RolePermissionDenied,
            );
            if authority != ScopedAuthorization::Admit {
                return authority;
            }
            let Some(_channel) = operation.unsigned.id_body.scope.channel_id else {
                return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
            };
            let standing = governance_standing(state, operation);
            if !standing
                .kept
                .is_some_and(|mask| mask.contains(action.allow.union(action.deny)))
            {
                ScopedAuthorization::NoEffect(ScopedRejectReason::RoleGrantExceedsAuthor)
            } else {
                ScopedAuthorization::Admit
            }
        }
        // ADR 0061: the oracle does not model category permissions; it
        // judges their authority only.
        DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_ROLES,
            ScopedRejectReason::RolePermissionDenied,
        ),
        DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_) => require_channel_permission(
            state,
            operation,
            RoomPermissions::MANAGE_ROLES,
            ScopedRejectReason::RolePermissionDenied,
        ),
        DecodedRoomScopedControlAction::RoleDefined(action) => {
            authorize_role_defined(state, operation, &action)
        }
        DecodedRoomScopedControlAction::RoleUpdated(action) => {
            authorize_role_updated(state, operation, &action)
        }
        DecodedRoomScopedControlAction::RoleDeleted(action) => {
            authorize_role_deleted(state, operation, &action)
        }
        DecodedRoomScopedControlAction::RoleAssigned(action) => {
            authorize_role_assigned(state, operation, &action)
        }
        DecodedRoomScopedControlAction::RoleUnassigned(action) => {
            authorize_role_unassigned(state, operation, &action)
        }
        DecodedRoomScopedControlAction::AdminAppointed(action) => {
            authorize_admin_appointed(state, operation, &action)
        }
        DecodedRoomScopedControlAction::AdminRemoved(action) => {
            authorize_admin_removed(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ChannelAccessRevoked(action) => {
            authorize_channel_access_revoked(state, operation, &action)
        }
        DecodedRoomScopedControlAction::SpaceHistoryPolicySet(_) => {
            authorize_space_history_policy_set(state, operation)
        }
        DecodedRoomScopedControlAction::ChannelUpdated(_) => authorize_channel_setting(
            state,
            operation,
            ScopedRejectReason::ChannelUpdatePermissionDenied,
        ),
        DecodedRoomScopedControlAction::ChannelArchived(_) => authorize_channel_setting(
            state,
            operation,
            ScopedRejectReason::ChannelArchivePermissionDenied,
        ),
        DecodedRoomScopedControlAction::SpaceUpdated(action) => {
            authorize_space_updated(state, operation, &action)
        }
        DecodedRoomScopedControlAction::SpaceArchived(_) => {
            authorize_space_archived(state, operation)
        }
        DecodedRoomScopedControlAction::MessagePinned(action) => {
            authorize_message_pinned(state, operation, &action)
        }
        DecodedRoomScopedControlAction::MessageUnpinned(action) => {
            authorize_message_unpinned(state, operation, &action)
        }
        DecodedRoomScopedControlAction::OwnershipOffered(action) => {
            authorize_ownership_offered(state, operation, &action)
        }
        DecodedRoomScopedControlAction::OwnershipAccepted(action) => {
            authorize_ownership_accepted(state, operation, &action)
        }
        DecodedRoomScopedControlAction::OwnershipOfferClosed(action) => {
            authorize_ownership_offer_closed(state, operation, &action)
        }
        DecodedRoomScopedControlAction::WordFilterSet(_)
        | DecodedRoomScopedControlAction::WordFilterEntriesSet(_)
        | DecodedRoomScopedControlAction::AutoModSet(_)
        | DecodedRoomScopedControlAction::AutoModLinkDomainsSet(_) => require_permission(
            state,
            operation,
            RoomPermissions::MODERATE_MESSAGES,
            ScopedRejectReason::WordFilterPermissionDenied,
        ),
        DecodedRoomScopedControlAction::MessageApproved(_) => {
            authorize_message_approved(state, operation)
        }
        DecodedRoomScopedControlAction::MemberPurged(action) => {
            authorize_member_purged(state, operation, &action)
        }
        DecodedRoomScopedControlAction::ContentPruned(action) => {
            if !crate::content_moderation::prune_cutoff_allowed(
                action.before_ms,
                operation.unsigned.id_body.created_at_ms,
            ) {
                ScopedAuthorization::Reject(ScopedRejectReason::PruneCutoffAfterSigning)
            } else {
                authorize_content_pruned(state, operation)
            }
        }
        DecodedRoomScopedControlAction::ChannelSlowModeSet(_) => authorize_channel_setting(
            state,
            operation,
            ScopedRejectReason::SlowModePermissionDenied,
        ),
        // Threads (docs/design/threads.md): the fold oracle judges only the
        // permission each record needs; the governance evaluator is the
        // authority for the full thread rules.
        DecodedRoomScopedControlAction::ThreadCreated(_) => require_channel_permission(
            state,
            operation,
            RoomPermissions::CREATE_THREADS,
            ScopedRejectReason::ThreadPermissionDenied,
        ),
        DecodedRoomScopedControlAction::ThreadUpdated(_) => require_channel_permission(
            state,
            operation,
            RoomPermissions::NONE,
            ScopedRejectReason::ThreadPermissionDenied,
        ),
        DecodedRoomScopedControlAction::ForumTagsSet(_) => authorize_channel_setting(
            state,
            operation,
            ScopedRejectReason::ForumTagsPermissionDenied,
        ),
        DecodedRoomScopedControlAction::ChannelAppSet(action) => {
            authorize_channel_app_set(state, operation, &action)
        }
        DecodedRoomScopedControlAction::NewMemberWaitSet(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_SPACE,
            ScopedRejectReason::NewMemberWaitPermissionDenied,
        ),
        DecodedRoomScopedControlAction::MemberTimedOut(action) => {
            if !crate::content_moderation::timeout_until_allowed(
                action.until_ms,
                operation.unsigned.id_body.created_at_ms,
            ) {
                ScopedAuthorization::Reject(ScopedRejectReason::TimeoutTooLong)
            } else {
                authorize_member_timed_out(state, operation, action.subject_account_id)
            }
        }
        DecodedRoomScopedControlAction::SpaceJoinGuardSet(set) => {
            let authorization = require_permission(
                state,
                operation,
                RoomPermissions::MANAGE_SPACE,
                ScopedRejectReason::JoinGuardPermissionDenied,
            );
            // GOV-06: at most one above the guards in its causal past.
            if matches!(authorization, ScopedAuthorization::Admit)
                && set.invite_generation > guard_ceiling_at(state, operation).saturating_add(1)
            {
                ScopedAuthorization::NoEffect(ScopedRejectReason::JoinGuardGenerationJump)
            } else {
                authorization
            }
        }
        // Space onboarding: the oracle checks authority only; the gate and
        // self-assigned roles are the governance rules' (not modelled here).
        DecodedRoomScopedControlAction::OnboardingSet(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_SPACE,
            ScopedRejectReason::OnboardingPermissionDenied,
        ),
        DecodedRoomScopedControlAction::OnboardingAccepted(_) => require_permission(
            state,
            operation,
            RoomPermissions::NONE,
            ScopedRejectReason::OnboardingMembershipMismatch,
        ),
        // B1.3: a step of its author's own Space chain; the buckets it opens are the
        // evaluator's (the fold reads no anchor).
        DecodedRoomScopedControlAction::CreationBucketOpened(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_CHANNELS,
            ScopedRejectReason::ChannelCreatePermissionDenied,
        ),
        DecodedRoomScopedControlAction::SpaceSoundAdded(_) => require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_SOUNDS,
            ScopedRejectReason::SoundPermissionDenied,
        ),
        DecodedRoomScopedControlAction::SpaceSoundUpdated(action) => {
            authorize_space_sound_changed(state, operation, action.sound_id)
        }
        DecodedRoomScopedControlAction::SpaceSoundRemoved(action) => {
            authorize_space_sound_changed(state, operation, action.sound_id)
        }
        // As the subject model: a member without the right sets nothing, and
        // its record stays.
        DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_) => {
            let standing = governance_standing(state, operation);
            let denied = ScopedRejectReason::SoundPermissionDenied;
            let verdict = standing.verdict(RoomPermissions::MANAGE_SOUNDS, denied);
            if !matches!(verdict, ScopedAuthorization::Reject(_)) {
                return verdict;
            }
            match standing.verdict(RoomPermissions::NONE, denied) {
                ScopedAuthorization::Admit => ScopedAuthorization::NoEffect(denied),
                verdict => verdict,
            }
        }
        // GROUP links participate in the oracle's admission parity probes.
        // The existing SPACE link oracle boundary stays unchanged.
        DecodedRoomScopedControlAction::JoinLinkCreated(_)
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) =>
        {
            require_permission(
                state,
                operation,
                RoomPermissions::INVITE,
                ScopedRejectReason::InvitePermissionDenied,
            )
        }
        DecodedRoomScopedControlAction::JoinLinkRevoked(revoke)
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) =>
        {
            let Some(link) = state.admitted.get(&revoke.link_operation_id) else {
                return ScopedAuthorization::Pending {
                    missing: vec![(operation.unsigned.id_body.scope, revoke.link_operation_id)],
                };
            };
            if !matches!(
                decode_room_scoped_control_action(link),
                Ok(DecodedRoomScopedControlAction::JoinLinkCreated(_))
            ) || !causal_past(state, operation).contains(&revoke.link_operation_id)
            {
                return ScopedAuthorization::Reject(ScopedRejectReason::InvalidJoinLinkContext);
            }
            if !state.is_effective(revoke.link_operation_id)
                && state.ineffective.get(&revoke.link_operation_id)
                    != Some(&ScopedRejectReason::GroupApprovalRequired)
            {
                return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
            }
            let withdrawing_own_pending = operation.unsigned.id_body.author_account_id
                == link.unsigned.id_body.author_account_id
                && state.ineffective.get(&revoke.link_operation_id)
                    == Some(&ScopedRejectReason::GroupApprovalRequired);
            if !withdrawing_own_pending
                && state.owned_link(operation).is_err()
                && !author_is_admin(state, operation)
            {
                return ScopedAuthorization::NoEffect(ScopedRejectReason::InvitePermissionDenied);
            }
            require_permission(
                state,
                operation,
                if operation.unsigned.id_body.author_account_id
                    == link.unsigned.id_body.author_account_id
                {
                    RoomPermissions::NONE
                } else {
                    RoomPermissions::INVITE
                },
                ScopedRejectReason::InvitePermissionDenied,
            )
        }
        DecodedRoomScopedControlAction::JoinLinkCreated(_)
        | DecodedRoomScopedControlAction::JoinLinkRevoked(_) => {
            ScopedAuthorization::NoEffect(ScopedRejectReason::UnknownToThisBuild)
        }
        // P-SPACE-CHECKPOINTS: this fold, the subject model's oracle, does
        // not recompute checkpoints; it keeps one without effect, as a build
        // from before them does.
        DecodedRoomScopedControlAction::GovernanceCheckpoint(_) => {
            ScopedAuthorization::NoEffect(ScopedRejectReason::UnknownToThisBuild)
        }
        // P-FORWARD-COMPAT slice 4: kept without effect, as the subject
        // model keeps it.
        DecodedRoomScopedControlAction::Unknown(_) => {
            ScopedAuthorization::NoEffect(ScopedRejectReason::UnknownToThisBuild)
        }
    }
}

/// The `SPACE_GOVERNANCE`/`CHANNEL_AUTHORITY` counterpart of the writer-lane
/// dependency check below: `previous_operation_id` (a device's own chain)
/// and `causal_parents` (same-scope cross-device references, such as an
/// acceptance naming its invite) that are not yet admitted anywhere are
/// named as missing evidence, never a rejection and never silently masked
/// by a downstream check -- such as permission -- that would otherwise blame
/// the wrong cause for an operation that simply has not seen its
/// predecessor yet.
///
/// A dependency that resolves to an admitted operation of another scope is a
/// `CrossScopeDependency` rejection, as it is for content (ADR 0055 plan
/// slices S30 and S34a). A message-kind operation lives in a writer lane,
/// never in a governance scope, and admitting on it would make governance
/// depend on content, which the two phases (see the module documentation)
/// rule out. And a channel's operation that followed a Space-scope one could
/// claim a position against a revocation there that no other device can
/// weigh, so a channel learns of every loss through a record in its own
/// scope instead (see "Losses in channels" in the module documentation),
/// while a Space-scope operation never follows what only a channel's members
/// see. Until such an operation is admitted, the dependency is simply
/// missing, like any other. Unlike [`validate_direct_dependencies`], this
/// does not check sequence continuity: this slice has no per-device
/// chain-continuity rule for governance-scope operations (see the
/// accompanying report).
fn validate_governance_dependencies(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let mut candidates = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        candidates.push(previous);
    }
    candidates.sort_unstable();
    candidates.dedup();

    let mut missing = Vec::new();
    for candidate_id in candidates {
        match state.admitted.get(&candidate_id) {
            None => missing.push((body.scope, candidate_id)),
            Some(parent) if parent.unsigned.id_body.scope != body.scope => {
                return Err(ScopedAuthorization::Reject(
                    ScopedRejectReason::CrossScopeDependency,
                ));
            }
            Some(_) => {}
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ScopedAuthorization::Pending { missing })
    }
}

fn authorize_space_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if validate_space_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidSpaceCreatedContext);
    }
    if state.genesis.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::DuplicateSpaceGenesis);
    }
    ScopedAuthorization::Admit
}

fn authorize_channel_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if validate_channel_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    }
    let body = &operation.unsigned.id_body;
    // `validate_channel_created_context` only binds the carried channel body
    // to this scope; it does not require this to be the channel scope's
    // structurally first operation, so the reducer enforces that itself.
    let is_channel_genesis_sequence = body.author_seq == 1
        && body.previous_operation_id.is_none()
        && body.causal_parents.is_empty();
    if !is_channel_genesis_sequence {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    }
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelCreatedContext);
    };
    if state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelAlreadyExists);
    }
    let created = require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::ChannelCreatePermissionDenied,
    );
    // Never-brick SP-1: the evaluator's per-device creation rate on signed time.
    if created == ScopedAuthorization::Admit {
        let author = (
            body.author_account_id,
            body.author_device_id,
            body.author_device_generation,
        );
        let burst_start = state.channel_creations.get(&author).and_then(|creations| {
            creations
                .range(..(body.created_at_ms, operation.unsigned.operation_id))
                .rev()
                .nth(hub_core::limits::ROOM_CHANNEL_CREATION_BURST - 1)
                .map(|(signed, _)| *signed)
        });
        if burst_start.is_some_and(|signed| {
            body.created_at_ms.saturating_sub(signed)
                < hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS
        }) {
            return ScopedAuthorization::NoEffect(ScopedRejectReason::ChannelCreationRate);
        }
    }
    let marks_expressions = match decode_room_scoped_control_action(operation) {
        Ok(DecodedRoomScopedControlAction::ChannelCreated(action)) => {
            super::marks_expressions_channel(&action)
        }
        _ => false,
    };
    if !marks_expressions || created != ScopedAuthorization::Admit {
        return created;
    }
    // Review M2: the expressions channel also takes manage_expressions, as
    // the evaluator's rule does.
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_EXPRESSIONS,
        ScopedRejectReason::ExpressionsChannelCreatePermissionDenied,
    )
}

// Approval is read only in the issuance causal past; concurrent and future
// policies cannot rewrite an invitation's admission contract.
fn group_approval_required_at(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> bool {
    if state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
        return false;
    }
    let past = causal_past(state, operation);
    let policies: Vec<_> = state
        .admitted
        .iter()
        .filter(|(id, _)| past.contains(id) && state.is_effective(**id))
        .filter_map(
            |(id, record)| match decode_room_scoped_control_action(record).ok()? {
                DecodedRoomScopedControlAction::SpaceJoinPolicySet(set) => {
                    Some((*id, record, set.policy))
                }
                _ => None,
            },
        )
        .collect();
    let latest = |seen_only: bool| {
        policies
            .iter()
            .filter(|(id, _, _)| !seen_only || past.contains(id))
            .filter(|(id, _, _)| {
                !policies.iter().any(|(other, record, _)| {
                    other != id
                        && (!seen_only || past.contains(other))
                        && causal_past(state, record).contains(id)
                })
            })
            .max_by_key(|(id, record, _)| {
                (
                    if state.owned_link(record).is_ok() {
                        2
                    } else if author_is_admin(state, record) {
                        1
                    } else {
                        0
                    },
                    record.unsigned.id_body.created_at_ms,
                    *id,
                )
            })
    };
    latest(true).is_some_and(|(_, _, policy)| *policy == RoomScopedJoinPolicy::APPROVAL)
}
fn group_link_admits(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    link_id: RoomOperationId,
) -> ScopedAuthorization {
    let Some((_, link)) = state.group_links.get(&link_id) else {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    };
    let past = causal_past(state, operation);
    if !past.contains(&link_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidJoinLinkContext);
    }
    if link
        .expires_at_ms
        .is_some_and(|expiry| operation.unsigned.id_body.created_at_ms >= expiry)
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::JoinLinkExpired);
    }
    if state
        .group_link_revocations
        .get(&link_id)
        .is_some_and(|revokes| revokes.iter().any(|id| past.contains(id)))
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::JoinLinkRevoked);
    }
    let uses = state
        .admitted
        .iter()
        .filter(|(id, _)| past.contains(id) && state.is_effective(**id))
        .filter(|(_, record)| {
            matches!(decode_room_scoped_control_action(record),
                Ok(DecodedRoomScopedControlAction::TargetInviteCreated(invite))
                    if invite.ext.link==Some(link_id))
        })
        .count();
    if link
        .max_uses
        .is_some_and(|limit| uses >= usize::from(limit))
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::JoinLinkUsedUp);
    }
    if !issuer_invites_at(state, state.admitted.get(&link_id).unwrap(), operation) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::JoinLinkCreatorLostRight);
    }
    ScopedAuthorization::Admit
}

/// Issuance requires INVITE and, for GROUP links, current causal link standing.
fn authorize_target_invite_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let permission = require_permission(
        state,
        operation,
        RoomPermissions::INVITE,
        ScopedRejectReason::InvitePermissionDenied,
    );
    if permission != ScopedAuthorization::Admit {
        return permission;
    }
    if let Some(reason) = join_refused_at(
        state,
        operation,
        false,
        &invite_generations_of(state, operation),
    ) {
        return ScopedAuthorization::NoEffect(reason);
    }
    if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        && let Ok(DecodedRoomScopedControlAction::TargetInviteCreated(invite)) =
            decode_room_scoped_control_action(operation)
        && let Some(link) = invite.ext.link
    {
        return group_link_admits(state, operation, link);
    }
    permission
}

/// Moderation pack: why `operation`, a join through an invite (and link)
/// minted under `generations`, has no effect, as `Ctx::join_refused` reads
/// it: of the join guards in force for it ([`guard_in_force`]) the latest
/// is in lockdown, or one names a later invite generation; for a `join` (an
/// acceptance) any other guard whose causal past does not hold it refuses it
/// by its own lockdown or later generation, unless a later guard that had
/// seen both admits it by its own values (GOV-01). The evaluator's handover
/// shield (GOV-01a) is not modelled here, as onboarding is not.
fn join_refused_at(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    join: bool,
    generations: &[u32],
) -> Option<ScopedRejectReason> {
    let oldest = generations.iter().copied().min();
    let mut latest: Option<((u64, RoomOperationId), bool)> = None;
    let mut generation = 0_u32;
    let (mut unseen_lockdown, mut unseen_generation) = (false, false);
    let mut past = None;
    let guards = join_guards(state);
    let operation_id = operation.unsigned.operation_id;
    for (&id, guard) in &guards {
        if guard_in_force(state, operation, id, guard, &mut past) {
            generation = generation.max(guard.invite_generation);
            let key = (guard.created_at_ms, id);
            if latest.is_none_or(|(latest, _)| key > latest) {
                latest = Some((key, guard.lockdown));
            }
            continue;
        }
        let raises = oldest.is_some_and(|minted| minted < guard.invite_generation);
        // GOV-01: a later guard that had seen this one and the join, and
        // admits the join by its own values, takes the unseen refusal back.
        let taken_back = || {
            guards.iter().any(|(later_id, later)| {
                *later_id != id
                    && !later.lockdown
                    && oldest.is_none_or(|minted| minted >= later.invite_generation)
                    && later.past.contains(&id)
                    && later.past.contains(&operation_id)
            })
        };
        // GOV-01a: only a join is refused by a guard it had not seen.
        if join
            && (guard.lockdown || raises)
            && !guard.past.contains(&operation_id)
            && !taken_back()
        {
            unseen_lockdown |= guard.lockdown;
            unseen_generation |= raises;
        }
    }
    if latest.is_some_and(|(_, lockdown)| lockdown) {
        return Some(ScopedRejectReason::SpaceLockedDown);
    }
    if oldest.is_some_and(|minted| minted < generation) {
        return Some(ScopedRejectReason::InviteFromBeforeLockdown);
    }
    if unseen_lockdown {
        return Some(ScopedRejectReason::SpaceLockedDown);
    }
    unseen_generation.then_some(ScopedRejectReason::InviteFromBeforeLockdown)
}

/// Whether the join guard `guard` (operation `id`) is in force for
/// `operation`, as `Ctx::guard_in_force` reads it: signed no later than the
/// operation's signed time plus the skew, or in its causal past (`past`
/// caches that walk, taken only for a guard signed after it).
fn guard_in_force(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    id: RoomOperationId,
    guard: &ScopedJoinGuard,
    past: &mut Option<BTreeSet<RoomOperationId>>,
) -> bool {
    let bound = operation
        .unsigned
        .id_body
        .created_at_ms
        .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    // GOV-06: a guard that had seen the operation is never in force for it.
    (guard.created_at_ms <= bound && !guard.past.contains(&operation.unsigned.operation_id))
        || past
            .get_or_insert_with(|| causal_past(state, operation))
            .contains(&id)
}

/// GOV-06: the highest invite generation of the effective join guards in
/// `operation`'s causal past, 0 for none, as `Ctx::guard_ceiling` reads it.
fn guard_ceiling_at(state: &ScopedSpaceState, operation: &SignedRoomScopedOperation) -> u32 {
    let past = causal_past(state, operation);
    join_guards(state)
        .iter()
        .filter(|(id, _)| past.contains(id))
        .map(|(_, guard)| guard.invite_generation)
        .max()
        .unwrap_or(0)
}

/// The invite generation in force for `operation`: the highest of every
/// join guard in force for it, 0 for none, as `Ctx::generation_for` reads it.
fn generation_for(
    state: &ScopedSpaceState,
    guards: &BTreeMap<RoomOperationId, ScopedJoinGuard>,
    operation: &SignedRoomScopedOperation,
) -> u32 {
    let mut past = None;
    guards
        .iter()
        .filter(|(id, guard)| guard_in_force(state, operation, **id, guard, &mut past))
        .map(|(_, guard)| guard.invite_generation)
        .max()
        .unwrap_or(0)
}

/// The invite generations a join through `invitation` rests on: its own
/// and its join link's, each claim standing up to the generation in force
/// for its record, as `Ctx::invite_generations` reads them.
fn invite_generations_of(
    state: &ScopedSpaceState,
    invitation: &SignedRoomScopedOperation,
) -> Vec<u32> {
    let Ok(DecodedRoomScopedControlAction::TargetInviteCreated(invite)) =
        decode_room_scoped_control_action(invitation)
    else {
        return Vec::new();
    };
    let guards = join_guards(state);
    let claimed = |claim: Option<u32>, record: &SignedRoomScopedOperation| match claim {
        None | Some(0) => 0,
        Some(claim) => claim.min(generation_for(state, &guards, record)),
    };
    let mut generations = vec![claimed(invite.ext.generation, invitation)];
    if let Some(link) = invite.ext.link
        && let Some(record) = state.admitted.get(&link)
        && let Ok(DecodedRoomScopedControlAction::JoinLinkCreated(created)) =
            decode_room_scoped_control_action(record)
    {
        generations.push(claimed(created.ext.generation, record));
    }
    generations
}

fn authorize_target_invite_accepted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomTargetInviteAcceptanceAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    // Conventional MVP choice (no ADR text pins this down): a target invite
    // is accepted by a self-authored operation from the target account
    // itself, matching how every other self-service join in this codebase
    // works. See the accompanying report for the recorded gap.
    if body.author_account_id != action.target_account_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    let Some(invitation) = state.admitted.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Pending {
            missing: vec![(body.authority.space_scope, action.invite_operation_id)],
        };
    };
    // An invite a loss of its issuer left without effect is judged at the
    // acceptance below, which that loss voids only in its causal past.
    let invite = state
        .invites
        .get(&action.invite_operation_id)
        .or_else(|| state.lost_invites.get(&action.invite_operation_id));
    let Some(invite) = invite else {
        // An invite without effect is admitted but never recorded as one, and
        // a join through it has no effect either.
        let joined_through_ineffective =
            state.ineffective.contains_key(&action.invite_operation_id)
                && validate_target_invite_acceptance_context(invitation, operation).is_ok();
        return if joined_through_ineffective {
            ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference)
        } else {
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext)
        };
    };
    if invite.cancelled {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyCancelled);
    }
    if invite.accepted_by.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyAccepted);
    }
    if validate_target_invite_acceptance_context(invitation, operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    if let Err(verdict) = join_standing(state, operation, invitation) {
        return verdict;
    }
    if live_incarnation_in_past(state, operation, action.target_account_id) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::TargetAlreadyMember);
    }
    if group_approval_required_at(state, invitation) {
        let view = RoleView::at_acceptance(state, operation);
        let issuer = invitation.unsigned.id_body.author_account_id;
        let place = ScopedSpacePlace::of(state, invitation);
        let incarnation = route_incarnation(state, invitation);
        let named = hub_core::room_scoped_governance::decode_governance_record(invitation)
            .map(|record| record.header.authority.into_inner())
            .unwrap_or_default();
        // The reference oracle's empty headers infer authority from the past.
        // Wire records additionally bind the exact appointment they name.
        let admin = state.role_grants.iter().any(|(id, grant)| {
            grant.role_id.is_none()
                && grant.account_id == issuer
                && Some(grant.membership_operation_id) == incarnation
                && place.has_seen(&grant.place)
                && (named.is_empty() || named.contains(id))
                && !view.removed(grant)
        });
        let owner = state.owned_link(invitation).ok().is_some_and(|link| {
            let chain = state.ownership_chain(state.known_transfers());
            chain
                .iter()
                .position(|owned| owned.record == link)
                .and_then(|index| chain.get(index + 1))
                .is_none_or(|taker| taker.place.is_some_and(|place| !view.revoked_by(place)))
        });
        if !owner && !admin {
            return ScopedAuthorization::NoEffect(ScopedRejectReason::GroupApprovalRequired);
        }
    }
    if !issuer_invites_at(state, invitation, operation) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::InviteIssuerLostRight);
    }
    if let Some(reason) = join_refused_at(
        state,
        operation,
        true,
        &invite_generations_of(state, invitation),
    ) {
        return ScopedAuthorization::NoEffect(reason);
    }
    ScopedAuthorization::Admit
}

/// Whether an invite's issuer still holds `invite` at an acceptance of it
/// (ADR 0055 plan slice S39; see "Ownership" in the module documentation),
/// each loss counting only as [`RoleView::at_acceptance`] says: through the
/// ownership it held at the invite while no transfer the fold knows took it
/// there, else as a member there -- no denial of it that had seen the
/// invite and takes the incarnation the invite was issued under (see
/// [`route_incarnation`]) counts, and its default mask and the grants the
/// fold knows, as the revocations that count leave them (see
/// [`granted_at`]), hold `invite`.
fn issuer_invites_at(
    state: &ScopedSpaceState,
    invitation: &SignedRoomScopedOperation,
    acceptance: &SignedRoomScopedOperation,
) -> bool {
    if issuer_removed_unseen(state, invitation, acceptance) {
        return false;
    }
    let invite = &invitation.unsigned.id_body;
    let view = RoleView::at_acceptance(state, acceptance);
    if let Ok(link) = state.owned_link(invitation) {
        let chain = state.ownership_chain(state.known_transfers());
        let taker = chain
            .iter()
            .position(|owned| owned.record == link)
            .and_then(|index| chain.get(index + 1));
        let kept =
            taker.is_none_or(|taker| taker.place.is_some_and(|taker| !view.revoked_by(taker)));
        if kept {
            return true;
        }
    }
    let denials = state.denials_of(invite.author_account_id);
    // The incarnation the invite was issued under: a denial takes the right
    // only from it -- a kick or leave ending it, or a ban.
    let incarnation = (!denials.is_empty())
        .then(|| route_incarnation(state, invitation))
        .flatten();
    let takes = |denial: &ScopedSpaceDenial| {
        denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
            || incarnation.is_none_or(|incarnation| denial.ended.contains(&incarnation))
    };
    if denials.iter().any(|(_, denial)| {
        takes(denial) && denial.place.has_seen_operation(invite) && view.revoked_by(&denial.place)
    }) {
        return false;
    }
    // The incarnations the invite's own past had ended before it: a denial
    // taking the invite's own incarnation counted above, or does not count.
    let ended: BTreeSet<RoomOperationId> = denials
        .iter()
        .filter(|(_, denial)| denial.place.has_seen_operation(invite) && !takes(denial))
        .flat_map(|(_, denial)| denial.ended.iter().copied())
        .collect();
    granted_at(state, invite.author_account_id, &view, &ended)
        .kept
        .contains(RoomPermissions::INVITE)
}

/// Whether a kick or ban of `invitation`'s issuer that ends the incarnation
/// it was issued under (see [`route_incarnation`]) had not seen `acceptance`
/// (owner decision 2026-11-20), as the evaluator's
/// `Ctx::issuer_removed_unseen` reads it: a removed member's earlier invites
/// and join links stop working, and a join the removal had seen keeps its
/// effect. A leave ends no invite.
fn issuer_removed_unseen(
    state: &ScopedSpaceState,
    invitation: &SignedRoomScopedOperation,
    acceptance: &SignedRoomScopedOperation,
) -> bool {
    let denials = state.denials_of(invitation.unsigned.id_body.author_account_id);
    if denials.is_empty() {
        return false;
    }
    let Some(incarnation) = route_incarnation(state, invitation) else {
        return false;
    };
    denials.iter().any(|(_, denial)| {
        (denial.kind == RoomScopedDenialKind::GRANT_REVOKED
            || denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED)
            && !denial
                .place
                .has_seen_operation(&acceptance.unsigned.id_body)
            && denial.ended.contains(&incarnation)
    })
}

/// Whether a join may found a membership despite denials of the joining
/// account (ADR 0055 owner decision 28). A join its denials' own authors had
/// already admitted -- at or below every denial's cutoff for its chain --
/// stands, and those denials end it. A join that had seen a denial stands
/// only through an invite issued after it, so no invite from before a kick,
/// ban or leave ever revives; and after a ban only through an invite that
/// also follows an admitted unban of that ban. A join concurrent with a
/// denial -- neither had seen the other -- stands, and the denial takes it
/// from then on (a ban as it holds the account, a kick or leave by ending
/// it, see [`end_concurrent_incarnations`]): never voided after the fact
/// (security hunt 2026-11-12, #2).
fn join_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    invitation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let device = body.author_device_id;
    let generation = body.author_device_generation;
    let mut invite_past = None;
    let mut join_past = None;
    for (denial_id, denial) in state.denials_of(body.author_account_id) {
        if denial.space_top(device, generation) >= body.author_seq {
            continue;
        }
        let past = invite_past.get_or_insert_with(|| causal_past(state, invitation));
        if !past.contains(&denial_id) {
            if join_past
                .get_or_insert_with(|| causal_past(state, operation))
                .contains(&denial_id)
            {
                return Err(ScopedAuthorization::NoEffect(
                    ScopedRejectReason::StaleInviteAfterDenial,
                ));
            }
            continue;
        }
        let unbanned = state
            .unbans
            .get(&denial_id)
            .is_some_and(|unbans| unbans.iter().any(|unban_id| past.contains(unban_id)));
        if denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED && !unbanned {
            return Err(ScopedAuthorization::NoEffect(
                ScopedRejectReason::BannedAccountJoin,
            ));
        }
    }
    Ok(())
}

/// Whether the acceptance `operation` by `account` had seen an incarnation
/// of `account` that no denial it had seen took (ADR 0054
/// `TargetAlreadyMember`; deep audit 2026-11-12, H1), as the evaluator's
/// `Ctx::live_incarnation_in_past` reads it: a denial, admitted with effect
/// or without, takes an incarnation it names or that was not founded after
/// it.
fn live_incarnation_in_past(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    account: AccountId,
) -> bool {
    let past = causal_past(state, operation);
    let denials: Vec<(RoomOperationId, Option<RoomOperationId>)> = past
        .iter()
        .filter_map(
            |id| match decode_room_scoped_control_action(state.admitted.get(id)?) {
                Ok(DecodedRoomScopedControlAction::Denial(action))
                    if action.subject_account_id == account =>
                {
                    Some((*id, action.grant_operation_id))
                }
                _ => None,
            },
        )
        .collect();
    state.incarnations.iter().any(|(founding, founder)| {
        *founder == account
            && past.contains(founding)
            && state
                .admitted
                .get(founding)
                .is_some_and(|founding_operation| {
                    let founding_past = causal_past(state, founding_operation);
                    !denials.iter().any(|(denial, named)| {
                        *named == Some(*founding) || !founding_past.contains(denial)
                    })
                })
    })
}

/// The refusal of an acceptance or cancellation of `invite_id` whose causal
/// past holds one of that invite by its own account (deep audit 2026-11-12,
/// H2), as the evaluator's `Ctx::invite_response` reads it.
fn repeated_invite_response(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    invite_id: RoomOperationId,
) -> Option<ScopedAuthorization> {
    let author = operation.unsigned.id_body.author_account_id;
    causal_past(state, operation).iter().find_map(|id| {
        let earlier = state.admitted.get(id)?;
        if earlier.unsigned.id_body.author_account_id != author {
            return None;
        }
        let reason = match decode_room_scoped_control_action(earlier) {
            Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action))
                if action.invite_operation_id == invite_id =>
            {
                ScopedRejectReason::TargetInviteAlreadyAccepted
            }
            Ok(DecodedRoomScopedControlAction::TargetInviteCancelled(action))
                if action.invite_operation_id == invite_id =>
            {
                ScopedRejectReason::TargetInviteAlreadyCancelled
            }
            _ => return None,
        };
        Some(ScopedAuthorization::Reject(reason))
    })
}

fn authorize_target_invite_cancelled(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomTargetInviteCancellationAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(invitation) = state.admitted.get(&action.invite_operation_id) else {
        return ScopedAuthorization::Pending {
            missing: vec![(body.authority.space_scope, action.invite_operation_id)],
        };
    };
    let Some(invite) = state.invites.get(&action.invite_operation_id) else {
        // Cancelling an invite without effect changes nothing.
        let cancels_ineffective = state.ineffective.contains_key(&action.invite_operation_id)
            && validate_target_invite_cancellation_context(invitation, operation).is_ok();
        return if cancels_ineffective
            && state.ineffective.get(&action.invite_operation_id)
                == Some(&ScopedRejectReason::GroupApprovalRequired)
        {
            if state.owned_link(operation).is_err()
                && !author_is_admin(state, operation)
                && operation.unsigned.id_body.author_account_id
                    != invitation.unsigned.id_body.author_account_id
            {
                ScopedAuthorization::NoEffect(ScopedRejectReason::InvitePermissionDenied)
            } else {
                require_permission(
                    state,
                    operation,
                    RoomPermissions::INVITE,
                    ScopedRejectReason::InvitePermissionDenied,
                )
            }
        } else if cancels_ineffective {
            ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference)
        } else {
            ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext)
        };
    };
    if invite.cancelled {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyCancelled);
    }
    if invite.accepted_by.is_some() {
        return ScopedAuthorization::Reject(ScopedRejectReason::TargetInviteAlreadyAccepted);
    }
    if validate_target_invite_cancellation_context(invitation, operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidTargetInviteContext);
    }
    // Conventional MVP choice: cancellation follows the same permission bit
    // as issuance (INVITE), not issuer identity, so an owner or another
    // invite-capable member may withdraw an invite too.
    require_permission(
        state,
        operation,
        RoomPermissions::INVITE,
        ScopedRejectReason::InvitePermissionDenied,
    )
}

/// Grants access to a channel (ADR 0055 plan slices S34b and S34c, owner
/// decision 32): to one membership incarnation of a member, every holder of
/// a role, or every member.
///
/// A member grant's membership must be the subject's latest incarnation, or
/// one a denial ended (ADR 0055 owner decision 28; see [`grant_membership`]):
/// a grant concurrent with a kick, ban or leave of that incarnation is still
/// admitted -- its issuer may already have built on it -- but it never gives
/// the subject a current lane, and the lanes of that incarnation keep only
/// what that denial's channel record lists, which for content its author had
/// not seen is nothing. Only a grant under a later incarnation, which
/// causally follows the denial, gives access again. A role grant names a role
/// definition of this Space (see [`granted_role_standing`]). A membership or
/// a role definition that itself has no effect leaves the grant without
/// effect too.
///
/// The grant needs `manage_channels` and access to the channel at its own
/// position, but for the channel creator's own first grant to itself (see
/// [`is_founding_self_grant`]), which needs the bit alone. One following a
/// live grant to the same grantee in its own causal past is refused as a
/// duplicate, and one concurrent with a revocation of a grant to the same
/// grantee has no effect: removal beats a concurrent addition, as it does
/// for roles.
fn authorize_channel_access_granted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomChannelAccessGrantedAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    let grantee = action.grantee;
    let named = match grantee {
        RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id,
        } => grant_membership(state, operation, account_id, membership_operation_id),
        RoomChannelAccessGrantee::Role { role_id } => {
            granted_role_standing(state, operation, role_id)
        }
        RoomChannelAccessGrantee::Everyone => Ok(()),
    };
    if let Err(verdict) = named {
        return verdict;
    }
    // The channel itself carries no operation-ID reference a `Pending` could
    // name; within one closed `reduce_scoped_space` call there is nothing
    // further to wait for, so an unknown channel is a hard rejection rather
    // than a named gap. See the accompanying report for this recorded gap.
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    // The grant's causal past, walked only once a grant to the same grantee
    // or a revocation of one makes it matter.
    let mut past: Option<BTreeSet<RoomOperationId>> = None;
    let earlier: Vec<RoomOperationId> = state.grants_to(channel_id, grantee).collect();
    if !earlier.is_empty() {
        let past = past.get_or_insert_with(|| causal_past(state, operation));
        let revoked_in_past: BTreeSet<RoomOperationId> = state
            .access_revocations
            .iter()
            .filter(|(revocation_id, _)| past.contains(*revocation_id))
            .map(|(_, revocation)| revocation.grant_operation_id)
            .collect();
        let follows_live_grant = earlier
            .iter()
            .any(|grant_id| past.contains(grant_id) && !revoked_in_past.contains(grant_id));
        if follows_live_grant {
            return ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessAlreadyGranted);
        }
    }
    // Conventional MVP choice: issuance is gated on manage_channels, the
    // closest existing permission bit to "manage a channel's membership";
    // the owner holds it and every channel without a special case.
    let verdict = if is_founding_self_grant(state, operation, channel_id, grantee) {
        require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_CHANNELS,
            ScopedRejectReason::ChannelAccessGrantPermissionDenied,
        )
    } else {
        require_channel_permission(
            state,
            operation,
            RoomPermissions::MANAGE_CHANNELS,
            ScopedRejectReason::ChannelAccessGrantPermissionDenied,
        )
    };
    if verdict != ScopedAuthorization::Admit {
        return verdict;
    }
    let grant_id = operation.unsigned.operation_id;
    let unseen_by: Vec<RoomOperationId> = state
        .known_access_revocations()
        .filter(|(_, revocation)| {
            revocation.channel_id == channel_id
                && revocation.grantee == grantee
                && !revocation.past.contains(&grant_id)
        })
        .map(|(revocation_id, _)| *revocation_id)
        .collect();
    if !unseen_by.is_empty() {
        let past = past.get_or_insert_with(|| causal_past(state, operation));
        if unseen_by
            .iter()
            .any(|revocation_id| !past.contains(revocation_id))
        {
            return ScopedAuthorization::NoEffect(ScopedRejectReason::ConcurrentRemoval);
        }
    }
    ScopedAuthorization::Admit
}

/// How the role `role_id` a channel's access grant names stands for it (ADR
/// 0055 plan slice S34c): `Pending` until an operation of that id is
/// admitted, reported in the Space scope roles live in; rejected when that
/// is no role definition of this Space
/// ([`validate_role_reference_context`]); and without effect when the
/// definition has none. A channel's operation has no position against the
/// Space scope, so a grant to a deleted role is admitted all the same, and
/// gives nothing, as nobody holds a deleted role.
fn granted_role_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    role_id: RoomOperationId,
) -> Result<(), ScopedAuthorization> {
    let Some(definition) = state.admitted.get(&role_id) else {
        let scope = operation.unsigned.id_body.authority.space_scope;
        return Err(ScopedAuthorization::Pending {
            missing: vec![(scope, role_id)],
        });
    };
    if validate_role_reference_context(definition, operation).is_err() {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidRoleContext,
        ));
    }
    if !state.roles.contains_key(&role_id) {
        return Err(ScopedAuthorization::NoEffect(
            ScopedRejectReason::IneffectiveReference,
        ));
    }
    Ok(())
}

/// Whether `operation`, a grant to `grantee` in `channel_id`, is the
/// channel's creator granting itself access in its first operation after the
/// creation (ADR 0055 plan slice S34c): the next operation of the creation's
/// own device chain, a member grant naming its own author. It needs
/// `manage_channels` but no access, which its author cannot hold before it
/// unless it is the owner or an Admin, so a member outside that class founds
/// a private channel it can read; any later grant needs access like all
/// channel governance, and a second such grant after a revocation of the
/// first is concurrent with that revocation and has no effect.
fn is_founding_self_grant(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
    grantee: RoomChannelAccessGrantee,
) -> bool {
    let body = &operation.unsigned.id_body;
    let RoomChannelAccessGrantee::Member { account_id, .. } = grantee else {
        return false;
    };
    let Some(channel) = state.channels.get(&channel_id) else {
        return false;
    };
    if account_id != body.author_account_id
        || body.author_seq != 2
        || body.previous_operation_id != Some(channel.operation_id)
    {
        return false;
    }
    state
        .admitted
        .get(&channel.operation_id)
        .is_some_and(|creation| space_chain(&creation.unsigned.id_body) == space_chain(body))
}

/// Revokes one access grant of its own channel (ADR 0055 plan slice S34c,
/// owner decision 32). The grant must be admitted -- `Pending` until it is,
/// in the channel's own scope, where it lives -- and bind as an access grant
/// of this channel ([`validate_channel_access_revocation_context`]), and the
/// revocation must causally follow it, since it names only a grant its author
/// saw. Revoking a grant that itself has no effect changes nothing. It needs
/// `manage_channels` and access to the channel at its own position. Once it
/// is admitted the grant is live no more, a grant to the same grantee
/// concurrent with it has no effect, and what the grant's subjects signed in
/// the channel past its window loses the access (see "Channel access" in the
/// module documentation). A second revocation of the same
/// grant is a loss of its own, as a second unassignment of a role is.
fn authorize_channel_access_revoked(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomChannelAccessRevokedAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    let grant_id = action.grant_operation_id;
    let Some(grant) = state.admitted.get(&grant_id) else {
        return ScopedAuthorization::Pending {
            missing: vec![(body.scope, grant_id)],
        };
    };
    if validate_channel_access_revocation_context(grant, operation).is_err() {
        return ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidChannelAccessRevocationContext,
        );
    }
    if !causal_past(state, operation).contains(&grant_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelAccessGrantNotCovered);
    }
    if !state.access_grants.contains_key(&grant_id) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::ChannelAccessRevokePermissionDenied,
    )
}

/// Whether `membership` founds an incarnation of `subject` that a channel
/// access grant, a role assignment or an Admin appointment `operation` may
/// name (ADR 0055 owner decisions 28 and 30): `Pending` until it is
/// admitted; its latest incarnation, or one a denial ended, which the grant
/// then never outlives; without effect for a membership that has none
/// itself; otherwise a mismatch.
fn grant_membership(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    subject: AccountId,
    membership: RoomOperationId,
) -> Result<(), ScopedAuthorization> {
    let Some(founding) = state.admitted.get(&membership) else {
        let scope = operation.unsigned.id_body.authority.space_scope;
        return Err(ScopedAuthorization::Pending {
            missing: vec![(scope, membership)],
        });
    };
    if state.incarnations.get(&membership) == Some(&subject) {
        return Ok(());
    }
    // A membership without effect is admitted but never recorded as one,
    // and a grant under it has no effect either.
    if state.ineffective.contains_key(&membership) && is_acceptance_of(founding, subject) {
        Err(ScopedAuthorization::NoEffect(
            ScopedRejectReason::IneffectiveReference,
        ))
    } else {
        Err(ScopedAuthorization::Reject(
            ScopedRejectReason::MembershipMismatch,
        ))
    }
}

/// Announces a channel key epoch (ADR 0055 owner decision 20).
///
/// The channel must exist, else `Reject(UnknownChannel)`: like channel
/// access grants, an epoch id names no operation a `Pending` could point
/// to, so an unknown channel is a hard rejection within this closed
/// reduction rather than a named gap.
///
/// A channel keeps every epoch it admits (plan slice S32; see "Channel key
/// epochs" in the module documentation), so the announcement's own
/// `previous_epoch_id` (an opaque [`hub_core::ids::ChannelKeyEpochId`]
/// hash, not an operation ID) resolves against all of them, not only the
/// current one:
/// - No previous named: an INITIAL --
///   `ChannelKeyEpochAnnouncementAction::validate_shape` already forces
///   `INITIAL` whenever `previous_epoch_id` is absent. Concurrent INITIALs
///   both stand (review R1); one that had an effective INITIAL of the line in
///   its causal past has no effect (`ChannelKeyEpochAlreadyInitialized`), as
///   the evaluator judges it.
/// - A previous named: it must stand for this channel as
///   [`channel_key_epoch_standing`] decides -- `Pending` until an
///   announcement of it is admitted, rejected when it is another channel's
///   -- and then [`validate_channel_key_epoch_context`] checks the strictly
///   increasing epoch number and the issuer/scope binding against its body.
///   It need not be the current epoch: of two rotations concurrent with each
///   other, both name the same predecessor and both are admitted, and
///   [`apply_admitted_governance`] keeps the first one admitted current.
///
/// An epoch id already admitted is refused too
/// (`ChannelKeyEpochAlreadyInitialized`): an epoch is announced once. A
/// `manage_channels` holder announces one for any reason and needs access to
/// the channel (ADR 0055 plan slice S34c). A non-manager cannot announce one:
/// the deep red-team round removed the reader-authored successor because no
/// fold-verifiable seal set exists. An initial epoch is a manager's alone.
fn authorize_channel_key_epoch(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &ChannelKeyEpochAnnouncementAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let channel_id = action.epoch.channel_id;
    if body.scope.channel_id.is_some() && !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    let mut initialised_before = false;
    let context_previous = match action.epoch.previous_epoch_id {
        None => {
            let initials: BTreeSet<RoomOperationId> = state
                .channel_key_epochs
                .values()
                .filter(|epoch| {
                    epoch.epoch_id_body.channel_id == channel_id
                        && epoch.epoch_id_body.previous_epoch_id.is_none()
                })
                .map(|epoch| epoch.operation_id)
                .collect();
            initialised_before = !initials.is_empty()
                && !reached_in_causal_past(state, operation, &initials).is_empty();
            None
        }
        Some(previous_id) => match channel_key_epoch_standing(state, channel_id, previous_id) {
            Ok(previous) => Some(&previous.epoch_id_body),
            Err(verdict) => return verdict,
        },
    };
    if validate_channel_key_epoch_context(operation, context_previous).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidChannelKeyEpochContext);
    }
    // Review G1(c), as the evaluator judges it: never dated before the
    // predecessor's announcement beyond the future-dated slack.
    let floor = body
        .created_at_ms
        .saturating_add(crate::governance::FUTURE_DATED_MS);
    if action
        .epoch
        .previous_epoch_id
        .and_then(|previous| state.channel_key_epochs.get(&previous))
        .and_then(|previous| state.admitted.get(&previous.operation_id))
        .is_some_and(|previous| previous.unsigned.id_body.created_at_ms > floor)
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::ClockBeforeParent);
    }
    let Ok(epoch_id) = derive_channel_key_epoch_id(&action.epoch) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if state.channel_key_epochs.contains_key(&epoch_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized);
    }
    let denied = ScopedRejectReason::ChannelKeyEpochPermissionDenied;
    let allowed = if body.scope.channel_id.is_some() {
        require_channel_permission(state, operation, RoomPermissions::MANAGE_CHANNELS, denied)
    } else {
        require_permission(state, operation, RoomPermissions::MANAGE_CHANNELS, denied)
    };
    match allowed {
        ScopedAuthorization::Admit if initialised_before => {
            ScopedAuthorization::NoEffect(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized)
        }
        other => other,
    }
}

/// How `epoch_id` stands for an operation of `channel_id` naming it (ADR
/// 0055 plan slice S32): the admitted epoch when it is one of this
/// channel's, current or not; `Reject(ChannelKeyEpochMismatch)` when it is
/// another channel's; `NoEffect(IneffectiveReference)` when only an
/// announcement without effect announced it; and `Pending` while no
/// announcement of it is admitted at all -- with an empty missing list,
/// since an epoch id names no operation.
fn channel_key_epoch_standing(
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
) -> Result<&ScopedChannelKeyEpoch, ScopedAuthorization> {
    if let Some(epoch) = state.channel_key_epochs.get(&epoch_id) {
        return if epoch.epoch_id_body.channel_id == channel_id {
            Ok(epoch)
        } else {
            Err(ScopedAuthorization::Reject(
                ScopedRejectReason::ChannelKeyEpochMismatch,
            ))
        };
    }
    let announced_without_effect = state.ineffective.keys().find_map(|operation_id| {
        let operation = state.admitted.get(operation_id)?;
        let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
            decode_room_scoped_control_action(operation)
        else {
            return None;
        };
        (derive_channel_key_epoch_id(&action.epoch).ok()? == epoch_id).then_some(action.epoch)
    });
    Err(match announced_without_effect {
        Some(epoch) if epoch.channel_id != channel_id => {
            ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch)
        }
        Some(_) => ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference),
        None => ScopedAuthorization::Pending {
            missing: Vec::new(),
        },
    })
}

/// Founds a category (ADR 0055 plan slice S20). `validate_category_created_context`
/// binds the carried id body to this operation's own scope (room match);
/// this function adds the two facts only the reducer's accumulated state
/// can supply: the derived identity must not already be admitted (mirrors
/// `authorize_channel_created`'s `ChannelAlreadyExists` guard -- a
/// collision only really happens on a replayed/duplicate operation, since
/// the id's nonce is random, but the check costs nothing and matches every
/// other "created" action's own defence in depth), and the author must
/// hold `manage_channels`.
fn authorize_category_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryCreatedAction,
) -> ScopedAuthorization {
    if validate_category_created_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidCategoryCreatedContext);
    }
    let Ok(category_id) = derive_room_category_id(&action.category) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if state.categories.contains_key(&category_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::CategoryAlreadyExists);
    }
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::CategoryCreatePermissionDenied,
    )
}

/// Renames and/or moves a category (ADR 0055 plan slice S20). The category
/// must already be admitted, else `Reject(UnknownCategory)`: like a channel
/// access grant's channel id, `category_id` names no operation a `Pending`
/// could point to, so a category this reduction has never admitted is a
/// hard rejection rather than a named gap -- if the matching
/// `CATEGORY_CREATED` simply has not been folded yet this round,
/// `reduce_scoped_space`'s fixed-point loop retries this operation next
/// round once it has (exactly as an out-of-order `CHANNEL_ACCESS_GRANTED`
/// self-heals against a not-yet-admitted channel).
///
/// Deliberately does not compare against the category's current name/order
/// or reject an update to an already-archived category: see
/// `ScopedSpaceCategory`'s doc comment for why plain overwrite is this
/// action's entire concurrency story, and `RoomCategoryArchivedAction`'s
/// doc comment for why archival leaves a category's other fields alone.
fn authorize_category_updated(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryUpdatedAction,
) -> ScopedAuthorization {
    if !state.categories.contains_key(&action.category_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory);
    }
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::CategoryUpdatePermissionDenied,
    )
}

/// Archives a category (ADR 0055 plan slice S20), terminal like target
/// invite cancellation: the category must exist (`Reject(UnknownCategory)`,
/// same self-healing reasoning as `authorize_category_updated`) and must
/// not already be archived (`Reject(CategoryAlreadyArchived)`, mirroring
/// `TargetInviteAlreadyCancelled`). That second check is also this action's
/// entire concurrency story: two concurrent archives of the same category
/// both name the same, unambiguous terminal state, so whichever is first in
/// `reduce_scoped_space`'s canonical operation order is admitted and the
/// other is rejected as redundant -- deterministic without any additional
/// causal-descent bookkeeping the legacy (pre-scoped) category system needs
/// to distinguish a concurrent archive from a stale sequential one.
fn authorize_category_archived(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomCategoryArchivedAction,
) -> ScopedAuthorization {
    let Some(category) = state.categories.get(&action.category_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownCategory);
    };
    if category.archived {
        return ScopedAuthorization::Reject(ScopedRejectReason::CategoryAlreadyArchived);
    }
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::CategoryArchivePermissionDenied,
    )
}

/// Places a channel in a category and/or an order (ADR 0055 plan slice
/// S20). The channel this placement lives in must exist
/// (`Reject(UnknownChannel)`, same shape as `authorize_channel_key_epoch`'s
/// own check), but `action.category_id` is deliberately **not** resolved
/// against [`ScopedSpaceState::category`] here, whether the id is unknown
/// to this reduction or names an archived category.
///
/// Owner decision 17 (ADR 0055, "scoped dependencies") forces `Pending`
/// only for a same-scope structural reference -- an operation's own
/// `previous_operation_id` or same-scope `causal_parents`, which
/// [`validate_governance_dependencies`] already applies uniformly to every
/// governance operation before this function ever runs. A placement's
/// `category_id` is neither of those: it is a cross-scope semantic
/// reference (this operation lives in the channel's own
/// `CHANNEL_AUTHORITY` scope; categories live in `SPACE_GOVERNANCE`) that
/// names no operation id a `Pending` verdict could point to, so decision 17
/// does not reach it, and this reducer does not invent a stall for it: an
/// admission budget that depended on Space-governance arrival order would
/// make a channel's visibility hostage to unrelated category timing, and a
/// hard rejection (the `UnknownChannel`-style treatment
/// `authorize_channel_access_granted` gives an unresolved channel id) would
/// make a channel's placement fail permanently just because its category
/// was created a moment later or was archived after the fact. Instead this
/// action is admitted whenever its own channel exists and the author holds
/// `manage_channels` and, since ADR 0055 plan slice S34c, access to the
/// channel, and the read side treats a `category_id` that
/// [`ScopedSpaceState::category`] does not resolve to a current, active
/// category as uncategorised (see [`ScopedChannelPlacement`]'s doc
/// comment) -- so a channel is never hidden by its category's state.
fn authorize_channel_placement_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    _action: &RoomChannelPlacementSetAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let Some(channel_id) = body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS,
        ScopedRejectReason::ChannelPlacementPermissionDenied,
    )
}

/// Sets or clears the Space's members-only avatar (ADR 0055 plan slice S24a,
/// owner decision 22). Unlike `authorize_category_created`/
/// `authorize_channel_created`, no dedicated context validator is needed:
/// `RoomSpaceAvatarSetAction` embeds no room-bound identity of its own to
/// bind (its `avatar`, when present, carries only the legacy image
/// reference and crypto material, not a scope or room selector), so there is
/// nothing beyond scope partition to check -- and that partition is already
/// enforced by `decode_room_scoped_control_action`'s own SPACE_GOVERNANCE-only
/// allow-list before this function is ever reached, exactly as it already is
/// for `authorize_target_invite_created`, which needs no separate scope
/// check for the identical reason. The Space owner holds every assignable
/// bit (including `manage_space`); an ordinary member holds only the
/// Space's default permissions and is refused. Concurrency is a plain
/// overwrite, exactly like `CategoryUpdated`/`ChannelPlacementSet`: see
/// [`apply_admitted_governance`]'s own `SpaceAvatarSet` arm.
fn authorize_space_avatar_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    require_info(
        state,
        operation,
        ScopedRejectReason::SpaceAvatarPermissionDenied,
    )
}

/// Sets the Space's join policy (ADR 0055 plan slice S25a, owner decision
/// 23). Unlike `authorize_category_created`/`authorize_channel_created`, no
/// dedicated context validator is needed: `RoomSpaceJoinPolicySetAction`
/// embeds no room-bound identity of its own to bind -- it carries only a
/// closed policy code, not a scope or room selector -- so there is nothing
/// beyond scope partition to check, and that partition is already enforced
/// by `decode_room_scoped_control_action`'s own SPACE_GOVERNANCE-only
/// allow-list before this function is ever reached, exactly as it already is
/// for `authorize_space_avatar_set`. The Space owner holds every assignable
/// bit (including `manage_space`); an ordinary member holds only the Space's
/// default permissions and is refused. Concurrency is a plain overwrite,
/// exactly like `CategoryUpdated`/`ChannelPlacementSet`/`SpaceAvatarSet`: see
/// [`apply_admitted_governance`]'s own `SpaceJoinPolicySet` arm.
fn authorize_space_join_policy_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_SPACE,
        ScopedRejectReason::SpaceJoinPolicyPermissionDenied,
    )
}

/// Sets the Space's history policy for new members (ADR 0055 plan slice S35;
/// see "History entitlement" in the module documentation), under exactly the
/// rule [`authorize_space_join_policy_set`] gives the join policy: no context
/// beyond the Space-scope partition `decode_room_scoped_control_action`
/// already enforced, `manage_space` at its own position, and a plain
/// overwrite in [`apply_admitted_governance`].
fn authorize_space_history_policy_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_SPACE,
        ScopedRejectReason::SpaceHistoryPolicyPermissionDenied,
    )
}

/// Renames a channel, sets its topic or deletes it (ADR 0055 plan slice
/// S41b; see "Channel and Space settings" in the module documentation). The
/// channel must exist (`Reject(UnknownChannel)`, the rule
/// [`authorize_channel_placement_set`] follows), and the author needs
/// `manage_channels` and access to the channel at its own position, else
/// `denied`: one that lost either concurrently has no effect. Nothing here
/// looks at whether the channel is already deleted -- a second deletion is
/// an idempotent no-op, and an update concurrent with or after a deletion
/// is admitted but never shown -- so which of them folds first never
/// decides what is admitted.
fn authorize_channel_setting(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    denied: ScopedRejectReason,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    require_channel_permission(state, operation, RoomPermissions::MANAGE_CHANNELS, denied)
}

/// Pins an app room's mini app (plan slice S1) under the rule
/// [`authorize_channel_setting`] gives a channel's settings, with
/// `install_app` for `manage_channels`: the channel must exist, and the
/// author needs the permission and access to it at its own position. Against
/// the current pin it had seen, `scoped_space::app_pin_refusal` decides.
fn authorize_channel_app_set(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomChannelAppSetAction,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    if state.channel_type(channel_id) != Some(RoomChannelType::APP) {
        return ScopedAuthorization::Reject(ScopedRejectReason::NotAnAppChannel);
    }
    let standing = governance_standing(state, operation);
    let verdict = both(
        standing.verdict_install_app(ScopedRejectReason::InstallAppPermissionDenied),
        standing
            .access
            .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied),
    );
    if verdict != ScopedAuthorization::Admit {
        return verdict;
    }
    let current = current_app_pin_in_causal_past(state, operation, channel_id);
    if let Some(reason) =
        super::app_pin_refusal(current.as_ref().map(|(_, current)| current), action)
    {
        return ScopedAuthorization::Reject(reason);
    }
    verdict
}

/// A pin author's named precedence in the conflict order (ADR 0055 design
/// section 3.1.4), the subject model's [`governance::cuts::named_precedence`]
/// as the fold reads it: the owner highest, then an Admin, a role holder and
/// a plain member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AppPinPrecedence {
    Member,
    RoleHolder,
    Admin,
    Owner,
}

/// A pin's place in the conflict order (see [`app_pin_conflict_key`]): its
/// state epoch first, so of concurrent pins the higher epoch is current
/// (HUNT-apps-7).
type AppPinKey = (u32, AppPinPrecedence, u64, RoomOperationId);

/// Each channel's current pins, by their conflict key: the operation id and
/// action of each.
type AppPinHeads =
    BTreeMap<RoomChannelId, BTreeMap<AppPinKey, (RoomOperationId, RoomChannelAppSetAction)>>;

/// Each channel's effective pins whose header states no app field, by
/// operation id, with their signed time (see [`ScopedSpaceState`]).
type AppPinFallback =
    BTreeMap<RoomChannelId, BTreeMap<RoomOperationId, (u64, RoomChannelAppSetAction)>>;

/// The precedence `operation`'s named authority proves (ADR 0055 design
/// section 3.1.4, check 2). A wire record states that authority in its
/// header, which is replayed exactly; a record whose header names none (the
/// reduction oracle's fixtures, and the fold histories of the design tests)
/// has it derived from the fold's own state, as authoring derives it.
fn app_pin_precedence(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> AppPinPrecedence {
    named_authority_precedence(state, operation)
        .unwrap_or_else(|| standing_precedence(state, operation))
}

/// The precedence `operation`'s governance header names, `None` when it
/// names no authority at all (see [`app_pin_precedence`]).
fn named_authority_precedence(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Option<AppPinPrecedence> {
    let record =
        decode_governance_record_body(operation.unsigned.id_body.operation_body.as_slice()).ok()?;
    let authority = record.header.authority.as_slice();
    if authority.is_empty() {
        return None;
    }
    let author = operation.unsigned.id_body.author_account_id;
    let first = authority[0];
    let Some(first_record) = state.admitted.get(&first) else {
        return Some(AppPinPrecedence::Member);
    };
    let owns = operation_ownership(state, first_record).filter(|(owner, _)| *owner == author);
    if owns.is_some() && state.is_effective(first) {
        return Some(AppPinPrecedence::Owner);
    }
    let incarnation = owns.map_or(first, |(_, membership)| membership);
    let mut precedence = AppPinPrecedence::Member;
    for named in &authority[1..] {
        let Some(named_record) = state.admitted.get(named) else {
            continue;
        };
        let claimed = match decode_room_scoped_control_action(named_record) {
            Ok(DecodedRoomScopedControlAction::AdminAppointed(appointment))
                if appointment.subject_account_id == author
                    && appointment.subject_membership_operation_id == incarnation
                    && state.is_effective(*named) =>
            {
                AppPinPrecedence::Admin
            }
            Ok(DecodedRoomScopedControlAction::RoleAssigned(_)) => AppPinPrecedence::RoleHolder,
            _ => AppPinPrecedence::Member,
        };
        precedence = precedence.max(claimed);
    }
    Some(precedence)
}

/// Whom an ownership record makes owner, and under which membership
/// incarnation: the genesis its founder, or an acceptance its author (see the
/// subject model's `ownership_of`). `None` for any other record.
fn operation_ownership(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Option<(AccountId, RoomOperationId)> {
    match decode_room_scoped_control_action(operation).ok()? {
        DecodedRoomScopedControlAction::SpaceCreated(created) => Some((
            created.genesis.creator_account_id,
            operation.unsigned.operation_id,
        )),
        DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
            let offer = state.admitted.get(&acceptance.offer_operation_id)?;
            let DecodedRoomScopedControlAction::OwnershipOffered(offer) =
                decode_room_scoped_control_action(offer).ok()?
            else {
                return None;
            };
            let author = operation.unsigned.id_body.author_account_id;
            (offer.new_owner_account_id == author)
                .then_some((author, offer.new_owner_membership_operation_id))
        }
        _ => None,
    }
}

/// The precedence the fold's own state proves for `operation`'s author at its
/// position: ownership first, then an Admin appointment, then any role
/// assignment of its current incarnation (see [`app_pin_precedence`]).
fn standing_precedence(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> AppPinPrecedence {
    if state.owned_link(operation).is_ok() {
        return AppPinPrecedence::Owner;
    }
    if author_is_admin(state, operation) {
        return AppPinPrecedence::Admin;
    }
    let author = operation.unsigned.id_body.author_account_id;
    let Some(incarnation) = state.membership(author) else {
        return AppPinPrecedence::Member;
    };
    let role_holder = state
        .loss_index()
        .accounts
        .get(&author)
        .is_some_and(|losses| {
            losses.grants.values().any(|grant| {
                grant.role_id.is_some() && grant.membership_operation_id == incarnation
            })
        });
    if role_holder {
        AppPinPrecedence::RoleHolder
    } else {
        AppPinPrecedence::Member
    }
}

/// A pin's place in the conflict order: its state epoch (HUNT-apps-7), then
/// the order of ADR 0055 design section 3.1.4: named precedence, time, then
/// id.
fn app_pin_conflict_key(
    state: &ScopedSpaceState,
    pin: RoomOperationId,
    created_at_ms: u64,
    state_epoch: u32,
) -> AppPinKey {
    let precedence = state
        .admitted
        .get(&pin)
        .map_or(AppPinPrecedence::Member, |operation| {
            app_pin_precedence(state, operation)
        });
    (state_epoch, precedence, created_at_ms, pin)
}

/// The subject a pin writes: its channel's app field.
fn app_subject(channel_id: RoomChannelId) -> SubjectKey {
    SubjectKey::ChannelField {
        channel_id,
        field: ChannelField::App,
    }
}

/// The pin ids `operation`'s header names as the app field's heads, `None`
/// when its header writes no app field (the reduction oracle's fixtures carry
/// empty headers). An honest wire record names the pins it saw here.
fn stated_app_pin_supersedes(
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
) -> Option<Vec<RoomOperationId>> {
    let record =
        decode_governance_record_body(operation.unsigned.id_body.operation_body.as_slice()).ok()?;
    let subject = app_subject(channel_id);
    record
        .header
        .writes
        .as_slice()
        .iter()
        .find(|write| write.subject == subject)
        .map(|write| write.supersedes.as_slice().to_vec())
}

/// Of `candidates` (effective pins of one channel, each with its signed time),
/// the current one: those no other candidate had seen, the greatest by the
/// conflict order (see [`app_pin_conflict_key`]).
fn current_app_pin_among(
    state: &ScopedSpaceState,
    candidates: &[(RoomOperationId, u64, RoomChannelAppSetAction)],
) -> Option<(RoomOperationId, RoomChannelAppSetAction)> {
    let seen_by: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = candidates
        .iter()
        .filter_map(|(pin, _, _)| {
            state
                .admitted
                .get(pin)
                .map(|record| (*pin, causal_past(state, record)))
        })
        .collect();
    candidates
        .iter()
        .filter(|(pin, _, _)| {
            !candidates.iter().any(|(other, _, _)| {
                other != pin && seen_by.get(other).is_some_and(|seen| seen.contains(pin))
            })
        })
        .max_by_key(|(pin, created_at_ms, app)| {
            app_pin_conflict_key(state, *pin, *created_at_ms, app.state_epoch)
        })
        .map(|(pin, _, app)| (*pin, app.clone()))
}

/// The app pin `operation` had seen that is its channel's current one: the
/// greatest by [`app_pin_conflict_key`] among the pins its header names (of
/// those with effect), or -- for a record whose header names no app field --
/// among the effective pins in its causal past. The first reads the state the
/// subject model reads, in its named order; the second is the oracle's
/// headerless fallback.
fn current_app_pin_in_causal_past(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
) -> Option<(RoomOperationId, RoomChannelAppSetAction)> {
    if let Some(superseded) = stated_app_pin_supersedes(operation, channel_id) {
        let candidates: Vec<(RoomOperationId, u64, RoomChannelAppSetAction)> = superseded
            .into_iter()
            .filter(|pin| state.is_effective(*pin))
            .filter_map(|pin| {
                let record = state.admitted.get(&pin)?;
                let body = &record.unsigned.id_body;
                if body.scope.channel_id != Some(channel_id) {
                    return None;
                }
                let DecodedRoomScopedControlAction::ChannelAppSet(app) =
                    decode_room_scoped_control_action(record).ok()?
                else {
                    return None;
                };
                Some((pin, body.created_at_ms, app))
            })
            .collect();
        return current_app_pin_among(state, &candidates);
    }
    let past = causal_past(state, operation);
    let candidates: Vec<(RoomOperationId, u64, RoomChannelAppSetAction)> = state
        .channel_app_fallback
        .get(&channel_id)
        .into_iter()
        .flat_map(|pins| pins.iter())
        .filter(|(pin, _)| past.contains(*pin))
        .map(|(pin, (created_at_ms, app))| (*pin, *created_at_ms, app.clone()))
        .collect();
    current_app_pin_among(state, &candidates)
}

/// Applies an admitted pin: removes the pins it names as the app field's
/// heads and adds it, so the channel's heads are the pins no other current
/// one had seen, and the greatest by [`app_pin_conflict_key`] is its app.
fn apply_app_pin(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
    app: &RoomChannelAppSetAction,
) {
    let operation_id = operation.unsigned.operation_id;
    let created_at_ms = operation.unsigned.id_body.created_at_ms;
    let stated = stated_app_pin_supersedes(operation, channel_id);
    let removed: BTreeSet<RoomOperationId> = match &stated {
        Some(superseded) => superseded.iter().copied().collect(),
        None => {
            let targets: BTreeSet<RoomOperationId> = state
                .channel_app_heads
                .get(&channel_id)
                .into_iter()
                .flat_map(|heads| heads.values().map(|(pin, _)| *pin))
                .collect();
            reached_in_causal_past(state, operation, &targets)
        }
    };
    if stated.is_none() {
        state
            .channel_app_fallback
            .entry(channel_id)
            .or_default()
            .insert(operation_id, (created_at_ms, app.clone()));
    }
    // The operation joins `state.admitted` only after this apply, so its
    // precedence is read from the record itself.
    let key = (
        app.state_epoch,
        app_pin_precedence(state, operation),
        created_at_ms,
        operation_id,
    );
    let heads = state.channel_app_heads.entry(channel_id).or_default();
    heads.retain(|_, (pin, _)| !removed.contains(pin));
    heads.insert(key, (operation_id, app.clone()));
}

/// Approves a message the word filter holds (test round 1, T34) under the
/// rule [`authorize_channel_setting`] gives a channel's settings, with
/// `moderate_messages` for `manage_channels`: the channel must exist, and the
/// author needs the permission and access to it at its own position. The
/// fold keeps no approvals: the subject model's reads are the only ones.
fn authorize_message_approved(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::MODERATE_MESSAGES,
        ScopedRejectReason::MessageApprovalPermissionDenied,
    )
}

/// Purges a member's messages (P-MODERATION-SCALE section 2): its author
/// needs `delete_others_messages` at its own position, and it follows the
/// role order [`authorize_denial`] follows -- one facing the owner has no
/// effect, nor has one of an Admin its author had seen by anyone but the
/// owner.
fn authorize_member_purged(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomMemberPurgedAction,
) -> ScopedAuthorization {
    let verdict = require_permission(
        state,
        operation,
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        ScopedRejectReason::PurgePermissionDenied,
    );
    if !matches!(
        verdict,
        ScopedAuthorization::Admit | ScopedAuthorization::NoEffect(_)
    ) {
        return verdict;
    }
    let place = ScopedSpacePlace::of(state, operation);
    if state.owner_facing(&place, action.subject_account_id) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnerCannotBePurged);
    }
    let by_owner = state.owned_link(operation).is_ok();
    if verdict != ScopedAuthorization::Admit || by_owner {
        return verdict;
    }
    if admin_seen_at(state, &place, action.subject_account_id)
        || admin_racing_at(state, &place, action.subject_account_id)
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    verdict
}

/// A member's timeout (moderation pack): `moderate_members`, and the role
/// order a purge follows ([`authorize_member_purged`]).
fn authorize_member_timed_out(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    subject: AccountId,
) -> ScopedAuthorization {
    let verdict = require_permission(
        state,
        operation,
        RoomPermissions::MODERATE_MEMBERS,
        ScopedRejectReason::TimeoutPermissionDenied,
    );
    if !matches!(
        verdict,
        ScopedAuthorization::Admit | ScopedAuthorization::NoEffect(_)
    ) {
        return verdict;
    }
    let place = ScopedSpacePlace::of(state, operation);
    if state.owner_facing(&place, subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnerCannotBeTimedOut);
    }
    let by_owner = state.owned_link(operation).is_ok();
    if verdict != ScopedAuthorization::Admit || by_owner {
        return verdict;
    }
    if admin_seen_at(state, &place, subject) || admin_racing_at(state, &place, subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    verdict
}

/// Every record a governance record names (review G2): the versions its
/// header supersedes, the heads it read, its named authority, the Space
/// heads its anchor names, and the records its action references.
fn governance_named(
    operation: &SignedRoomScopedOperation,
    decoded: &DecodedRoomScopedControlAction,
) -> Vec<RoomOperationId> {
    let mut named = crate::governance::subject::action_references(decoded);
    if let Ok(record) =
        decode_governance_record_body(operation.unsigned.id_body.operation_body.as_slice())
    {
        let header = &record.header;
        for write in header.writes.as_slice() {
            named.extend(write.supersedes.as_slice().iter().copied());
        }
        for read in header.reads.as_slice() {
            named.extend(read.seen.as_slice().iter().copied());
        }
        named.extend(header.authority.as_slice().iter().copied());
        if operation.unsigned.id_body.scope.channel_id.is_some()
            && let Some(anchor) = record.action.ext.anchor
        {
            named.extend(anchor.space.into_inner());
        }
    }
    named.retain(|named| *named != operation.unsigned.operation_id);
    named
}

/// Prunes a channel's content (P-MODERATION-SCALE section 3) under the rule
/// [`authorize_channel_setting`] gives a channel's settings, needing
/// `delete_others_messages` beside `manage_channels`.
fn authorize_content_pruned(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::MANAGE_CHANNELS.union(RoomPermissions::DELETE_OTHERS_MESSAGES),
        ScopedRejectReason::PrunePermissionDenied,
    )
}

/// Renames the Space (ADR 0055 plan slice S41b) under exactly the rule
/// [`authorize_space_join_policy_set`] gives the join policy: `manage_space`
/// at its own position, and a plain overwrite in
/// [`apply_admitted_governance`]. A rename after the Space's deletion is
/// admitted but never shown.
fn authorize_space_updated(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &hub_core::room_scoped_control::RoomSpaceUpdatedAction,
) -> ScopedAuthorization {
    // Shape lets an empty name through: it unnames a group. A Space keeps one.
    let group = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
    if !group
        && action
            .name
            .as_ref()
            .is_some_and(|name| name.as_str().is_empty())
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    }
    // Test round 1, GIFs, design decision 7.2: the GIF rating is Space
    // management, never `edit_info`; a rating-only update is the reason
    // `validate_shape` accepts an update with no name or description.
    if action.ext.giphy_rating.is_some() {
        return require_permission(
            state,
            operation,
            RoomPermissions::MANAGE_SPACE,
            ScopedRejectReason::SpaceUpdatePermissionDenied,
        );
    }
    require_info(
        state,
        operation,
        ScopedRejectReason::SpaceUpdatePermissionDenied,
    )
}

/// Deletes the Space (ADR 0055 plan slice S41b): owner-only, checked like an
/// Admin appointment ([`authorize_admin_appointed`]). Terminal and
/// idempotent: a second deletion is admitted as a no-op and the first one
/// the fold applies is kept.
fn authorize_space_archived(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    if let Err(unowned) = state.owned_link(operation) {
        return not_owner(unowned, ScopedRejectReason::SpaceArchiveNotOwner);
    }
    ScopedAuthorization::Admit
}

/// The verdict of an owner-only operation whose author the Space's ownership
/// does not stand for at its position (ADR 0055 plan slice S38): without
/// effect when a transfer took an ownership it had held, refused when it
/// never owned the Space there.
fn not_owner(unowned: Unowned, reason: ScopedRejectReason) -> ScopedAuthorization {
    match unowned {
        Unowned::Lost => ScopedAuthorization::NoEffect(reason),
        Unowned::Never => ScopedAuthorization::Reject(reason),
    }
}

/// Offers the Space (ADR 0063; see "Ownership" in the module
/// documentation): never to its own author, which must own the Space at the
/// offer's position (see [`not_owner`]).
fn authorize_ownership_offered(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    _action: &RoomOwnershipOfferedAction,
) -> ScopedAuthorization {
    if validate_ownership_offer_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidOwnershipOfferContext);
    }
    match state.owned_link(operation) {
        Ok(_) => ScopedAuthorization::Admit,
        Err(unowned) => not_owner(unowned, ScopedRejectReason::OwnershipOfferNotOwner),
    }
}

/// Hands the Space over at the heir's acceptance (ADR 0063): of an offer
/// with effect, by its heir, that had seen no close of the offer, to an
/// incarnation no denial the acceptance had seen took; one it had not seen
/// meets the new owner instead (see [`ScopedSpaceState::owner_facing`]).
/// Of two acceptances of one link, canonical order admits the first; the
/// evaluator's dispute rule differs here (difference 9).
fn authorize_ownership_accepted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomOwnershipAcceptedAction,
) -> ScopedAuthorization {
    let Some(offer_operation) = state.admitted.get(&action.offer_operation_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidOwnershipAcceptanceContext);
    };
    if validate_ownership_acceptance_context(offer_operation, operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidOwnershipAcceptanceContext);
    }
    let Some(offer) = state.offers.get(&action.offer_operation_id) else {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    };
    let place = ScopedSpacePlace::of(state, operation);
    let closed = state
        .offer_closes
        .iter()
        .filter(|(_, offer_id)| **offer_id == action.offer_operation_id)
        .filter_map(|(close_id, _)| state.admitted.get(close_id))
        .any(|close| place.has_seen_operation(&close.unsigned.id_body));
    if closed {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnershipOfferClosed);
    }
    let acceptance_id = operation.unsigned.operation_id;
    if state
        .known_transfers()
        .any(|(other, transfer)| *other != acceptance_id && transfer.from == offer.from)
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnershipAlreadyHandedOver);
    }
    if new_owner_removed(state, operation, offer.heir, offer.membership_operation_id) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnershipTargetNotMember);
    }
    ScopedAuthorization::Admit
}

/// Closes an ownership offer (ADR 0063): by the offering account or the
/// heir, with no standing.
fn authorize_ownership_offer_closed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomOwnershipOfferClosedAction,
) -> ScopedAuthorization {
    let bound = state
        .admitted
        .get(&action.offer_operation_id)
        .is_some_and(|offer| validate_ownership_offer_closed_context(offer, operation).is_ok());
    if bound {
        ScopedAuthorization::Admit
    } else {
        ScopedAuthorization::Reject(ScopedRejectReason::InvalidOwnershipClosureContext)
    }
}

/// Whether a denial the acceptance `operation` had seen took the
/// incarnation `membership` of its heir `subject` (ADR 0063): a kick or
/// leave ending it, or a ban it was not founded after.
fn new_owner_removed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    subject: AccountId,
    membership: RoomOperationId,
) -> bool {
    let mut place = None;
    let mut founding_past = None;
    state
        .denials_of(subject)
        .into_iter()
        .any(|(denial_id, denial)| {
            let seen = place
                .get_or_insert_with(|| ScopedSpacePlace::of(state, operation))
                .has_seen(&denial.place);
            if !seen {
                return false;
            }
            if denial.kind != RoomScopedDenialKind::ACCOUNT_BANNED {
                return denial.ended.contains(&membership);
            }
            let past = founding_past.get_or_insert_with(|| {
                state
                    .admitted
                    .get(&membership)
                    .map(|founding| causal_past(state, founding))
                    .unwrap_or_default()
            });
            !past.contains(&denial_id)
        })
}

/// Pins a message of its own channel (ADR 0055 plan slice S41b; see "Pins"
/// in the module documentation). The channel must exist, and a pin that
/// follows a live pin of the same message -- one in its causal past that no
/// unpin in its causal past ended -- is refused as a duplicate
/// (`PinAlreadyLive`), which depends on that past alone. The pinned message
/// is not resolved: governance cannot read content, and the read side shows
/// only the pins whose messages it can show. It needs
/// `delete_others_messages` and access to the channel at its own position.
fn authorize_message_pinned(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomMessagePinnedAction,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    let target = action.message_create_operation_id;
    let same_target: Vec<(&RoomOperationId, &ScopedPin)> = state
        .pins
        .get(&channel_id)
        .into_iter()
        .flatten()
        .filter(|(_, pin)| pin.message_create_operation_id == target)
        .collect();
    if !same_target.is_empty() {
        let past = causal_past(state, operation);
        let follows_live_pin = same_target.iter().any(|(pin_id, pin)| {
            past.contains(*pin_id) && !pin.unpins.iter().any(|unpin| past.contains(unpin))
        });
        if follows_live_pin {
            return ScopedAuthorization::Reject(ScopedRejectReason::PinAlreadyLive);
        }
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::PIN_MESSAGES,
        ScopedRejectReason::PinPermissionDenied,
    )
}

/// Ends one pin of its own channel (ADR 0055 plan slice S41b; see "Pins" in
/// the module documentation). The pin must be a `MESSAGE_PINNED` of this
/// channel ([`validate_message_unpin_context`]) in the unpin's own causal
/// past, else `Reject(UnknownPin)`: once the unpin's direct dependencies are
/// admitted, so is everything in its past, so a pin not admitted by then is
/// none it could have seen. Ending a pin without effect changes nothing. It
/// needs `delete_others_messages` and access to the channel at its own
/// position; a second unpin of the same pin is admitted as a no-op.
fn authorize_message_unpinned(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomMessageUnpinnedAction,
) -> ScopedAuthorization {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    if !state.channels.contains_key(&channel_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownChannel);
    }
    let pin_id = action.pin_operation_id;
    let Some(pin) = state.admitted.get(&pin_id) else {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownPin);
    };
    let seen = reached_in_causal_past(state, operation, &BTreeSet::from([pin_id]));
    if validate_message_unpin_context(pin, operation).is_err() || !seen.contains(&pin_id) {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownPin);
    }
    let effective = state
        .pins
        .get(&channel_id)
        .is_some_and(|pins| pins.contains_key(&pin_id));
    if !effective {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    }
    require_channel_permission(
        state,
        operation,
        RoomPermissions::PIN_MESSAGES,
        ScopedRejectReason::PinPermissionDenied,
    )
}

/// The history policy a join reads (ADR 0055 plan slice S35): of the
/// `SPACE_HISTORY_POLICY_SET`s with effect in `acceptance`'s causal past, the
/// one the fold applied last -- the Space's own plain overwrite, judged within
/// that past alone, which one following every setting shares -- and
/// `ALL_RETAINED`, the genesis default, when there is none. A setting
/// concurrent with the join is never in its past, whatever the fold applied
/// first. Walks nothing while the Space has no setting.
fn join_history_policy(
    state: &ScopedSpaceState,
    acceptance: &SignedRoomScopedOperation,
) -> RoomHistoryEntitlement {
    if state.history_policies.is_empty() {
        return RoomHistoryEntitlement::ALL_RETAINED;
    }
    let settings: BTreeSet<RoomOperationId> = state.history_policies.keys().copied().collect();
    let latest = reached_in_causal_past(state, acceptance, &settings)
        .iter()
        .filter_map(|setting| state.history_policies.get(setting))
        .max_by_key(|(applied, _)| *applied)
        .map(|(_, history)| *history);
    latest.unwrap_or(RoomHistoryEntitlement::ALL_RETAINED)
}

/// The membership incarnation `operation`'s author acts under: the Space
/// genesis for a founder that never joined again; for any other author the
/// latest of its effective incarnations in the operation's causal past --
/// the one none of the others follows, the greatest id should several
/// qualify. `None` when the operation follows none of them. A member that
/// joined once, as nearly every one has, costs a walk down the operation's
/// past only as far as its join.
fn route_incarnation(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Option<RoomOperationId> {
    let author = operation.unsigned.id_body.author_account_id;
    let genesis = state.genesis_operation_id();
    if genesis.is_some() && state.memberships.get(&author) == genesis.as_ref() {
        return genesis;
    }
    let founded: BTreeSet<RoomOperationId> = state
        .incarnations
        .iter()
        .filter(|(_, account)| **account == author)
        .map(|(founding, _)| *founding)
        .collect();
    let followed: Vec<RoomOperationId> = reached_in_causal_past(state, operation, &founded)
        .into_iter()
        .collect();
    if followed.len() <= 1 {
        return followed.first().copied();
    }
    let pasts: Vec<BTreeSet<RoomOperationId>> = followed
        .iter()
        .filter_map(|founding| state.admitted.get(founding))
        .map(|founding| causal_past(state, founding))
        .collect();
    followed
        .iter()
        .copied()
        .filter(|founding| !pasts.iter().any(|other| other.contains(founding)))
        .max()
}

/// Admits `operation` if its author held `permission` at the operation's own
/// position (see [`governance_standing`]), else rejects it with `denied`.
/// One whose author had the permission until a denial of it, or a role or
/// Admin revocation, took it away there is admitted without effect instead,
/// and one in a channel scope that holds it only if a record not arrived yet
/// keeps it waits.
fn require_permission(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    permission: RoomPermissions,
    denied: ScopedRejectReason,
) -> ScopedAuthorization {
    governance_standing(state, operation).verdict(permission, denied)
}

fn require_info(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    denied: ScopedRejectReason,
) -> ScopedAuthorization {
    let standing = governance_standing(state, operation);
    let manage = standing.verdict(RoomPermissions::MANAGE_SPACE, denied);
    let info = standing.verdict(RoomPermissions::EDIT_INFO, denied);
    match (manage, info) {
        (ScopedAuthorization::Admit, _) | (_, ScopedAuthorization::Admit) => {
            ScopedAuthorization::Admit
        }
        (pending @ ScopedAuthorization::Pending { .. }, _)
        | (_, pending @ ScopedAuthorization::Pending { .. }) => pending,
        (effect @ ScopedAuthorization::NoEffect(_), _)
        | (_, effect @ ScopedAuthorization::NoEffect(_)) => effect,
        (denied, _) => denied,
    }
}

/// [`require_permission`] for an operation in a channel's authority scope,
/// which also needs access to the channel at its own position (ADR 0055 plan
/// slice S34c): the verdict of whichever requirement it fails worst (see
/// [`both`]), a missing permission reported before missing access.
fn require_channel_permission(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    permission: RoomPermissions,
    denied: ScopedRejectReason,
) -> ScopedAuthorization {
    let standing = governance_standing(state, operation);
    both(
        standing.verdict(permission, denied),
        standing
            .access
            .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied),
    )
}

/// How a governance operation's author stands at the operation's own
/// position (ADR 0055 owner decisions 28, 30 and 33). The owner holds every
/// assignable bit: in a channel's scope the owner of the chain the previous
/// pass enforced, in the Space scope an author the ownership stands for at
/// the operation (plan slice S38, see [`ScopedSpaceState::owned_link`]). In
/// a channel's scope any other author stands as its losses' records there
/// say (see [`channel_standing`]), an ownership a transfer took counting as
/// an Admin appointment the transfer removed. In the Space scope its
/// membership there is judged against its denials first (see
/// [`membership_at`]), and a member's permission there is then the Space's
/// default member mask united with what its role assignments and Admin
/// appointments give it there (see [`granted_at`]), having held every bit
/// where a transfer took its ownership.
fn governance_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Standing {
    let Some(genesis) = state.genesis.as_ref() else {
        return Standing::NONE;
    };
    let body = &operation.unsigned.id_body;
    let author = body.author_account_id;
    if let Some(channel_id) = body.scope.channel_id {
        if state
            .enforced_owner()
            .is_some_and(|(owner, _)| owner == author)
        {
            return Standing::OWNER;
        }
        return channel_standing(state, operation, channel_id);
    }
    let lost_ownership = match state.owned_link(operation) {
        Ok(_) => return Standing::OWNER,
        Err(unowned) => unowned == Unowned::Lost,
    };
    let view = RoleView::new(state, operation);
    let standing = match membership_at(state, operation) {
        MembershipAt::None => Standing::NONE,
        MembershipAt::JoinedWithoutEffect => Standing::settled(
            None,
            Some(genesis.default_member_permissions),
            ScopedRejectReason::IneffectiveReference,
        ),
        MembershipAt::Lost => Standing::settled(
            None,
            Some(granted_at(state, author, &view, &BTreeSet::new()).had),
            ScopedRejectReason::AfterDenialCutoff,
        ),
        MembershipAt::Member(ended) => {
            let granted = granted_at(state, author, &view, &ended);
            Standing::settled(
                Some(granted.kept),
                Some(granted.had),
                ScopedRejectReason::PermissionRevoked,
            )
        }
    };
    if lost_ownership {
        Standing {
            had: Some(RoomPermissions::ALL_ASSIGNABLE),
            ..standing
        }
    } else {
        standing
    }
}

/// A Space-scope governance operation's author's membership at the
/// operation's own position (ADR 0055 owner decision 28), for an author the
/// ownership does not stand for there.
enum MembershipAt {
    /// No effective membership, there or ever.
    None,
    /// Its only joins have no effect.
    JoinedWithoutEffect,
    /// A denial took its membership away before the operation.
    Lost,
    /// A member there. These are the founding operations of its
    /// incarnations that denials the operation follows ended: role
    /// assignments and Admin appointments of those no longer count there.
    Member(BTreeSet<RoomOperationId>),
}

/// `operation`'s author's membership at a Space-scope operation's own
/// position (ADR 0055 owner decision 28). An account no denial names is a
/// member there exactly when it is a current member, as before any denial
/// existed. For a denied account that ever held an effective membership, an
/// operation at or below every denial's cutoff for its chain was admitted by
/// every denier and is judged as a member's. One above some denial's cutoff
/// counts only if it causally follows the founding of a later incarnation of
/// its author -- a rejoin -- that itself causally follows each such denial;
/// otherwise it was concurrent with the denial of the incarnation it was
/// authored under, or followed it without a rejoin, and has no effect. A
/// channel's operations stand as that channel's records say instead (see
/// [`channel_standing`]).
///
/// Without an effective membership ever, an account is no member whatever
/// denial names it; one whose only join has no effect loses it the same way
/// the join did.
fn membership_at(state: &ScopedSpaceState, operation: &SignedRoomScopedOperation) -> MembershipAt {
    let body = &operation.unsigned.id_body;
    let author = body.author_account_id;
    let mut denials = state.denials_of(author);
    // A leave is its own subject's operation, never judged against itself.
    denials.retain(|(denial_id, _)| *denial_id != operation.unsigned.operation_id);
    if denials.is_empty() || !state.ever_member(author) {
        return if state.is_member(author) {
            MembershipAt::Member(BTreeSet::new())
        } else if joined_without_effect(state, author) {
            MembershipAt::JoinedWithoutEffect
        } else {
            MembershipAt::None
        };
    }
    let device = body.author_device_id;
    let generation = body.author_device_generation;
    let after: Vec<(RoomOperationId, &ScopedSpaceDenial)> = denials
        .iter()
        .filter(|(_, denial)| body.author_seq > denial.space_top(device, generation))
        .copied()
        .collect();
    if after.is_empty() {
        return MembershipAt::Member(BTreeSet::new());
    }
    let past = causal_past(state, operation);
    let rejoined = state.incarnations.iter().any(|(founding, account)| {
        *account == author
            && past.contains(founding)
            && state
                .admitted
                .get(founding)
                .is_some_and(|founding_operation| {
                    let founding_past = causal_past(state, founding_operation);
                    after
                        .iter()
                        .all(|(denial_id, _)| founding_past.contains(denial_id))
                })
    });
    if !rejoined {
        return MembershipAt::Lost;
    }
    let ended = after
        .iter()
        .flat_map(|(_, denial)| denial.ended.iter().copied())
        .collect();
    MembershipAt::Member(ended)
}

/// What role assignments and Admin appointments give an author at one
/// position, beside the Space's default member mask (see [`granted_at`]).
struct Granted {
    kept: RoomPermissions,
    had: RoomPermissions,
}

/// What `author` holds at the Space-scope operation `view` judges at (ADR
/// 0055 plan slice S33a, owner decision 30): the Space's default member
/// mask, every assignable bit for an Admin appointment, and a role's mask
/// there (see [`RoleView::role_mask`]) for a role assignment -- counting only
/// grants of its incarnations outside `ended`. `had` counts every such
/// grant, `kept` leaves out each one a revocation the fold knows of takes
/// away there. `author` is the operation's own, or (plan slice S39) the
/// issuer of the invite the operation accepts.
fn granted_at(
    state: &ScopedSpaceState,
    author: AccountId,
    view: &RoleView<'_>,
    ended: &BTreeSet<RoomOperationId>,
) -> Granted {
    let default = state
        .default_member_permissions()
        .unwrap_or(RoomPermissions::NONE);
    let mut writes = state.enforced.everyone_writes.clone();
    writes.extend(state.everyone_writes.clone());
    writes.retain(|_, write| view.revoked_by(&write.place));
    let (everyone, had, _) = everyone_layer(&writes, default);
    let mut granted = Granted {
        kept: everyone,
        had,
    };
    for grant in state.role_grants.values() {
        if grant.account_id != author || ended.contains(&grant.membership_operation_id) {
            continue;
        }
        let Some(role_id) = grant.role_id else {
            granted.had = RoomPermissions::ALL_ASSIGNABLE;
            if !view.removed(grant) {
                granted.kept = RoomPermissions::ALL_ASSIGNABLE;
            }
            continue;
        };
        let Some(role) = state.known_role(role_id) else {
            continue;
        };
        granted.had = granted.had.union(view.role_mask_had(&role));
        if !view.removed(grant) && !view.deleted(&role) {
            granted.kept = granted.kept.union(view.role_mask(&role));
        }
    }
    granted
}

/// Where a Space-scope governance operation stands against the role writes
/// and the role and Admin revocations the fold knows of (ADR 0055 plan slice
/// S33a, owner decision 30).
///
/// A revocation -- an unassignment, a role deletion, an Admin removal --
/// takes a grant away from the operation unless its own author had seen the
/// operation, so revoke beats a concurrent use and only one that follows the
/// operation leaves it standing. A role's mask follows the same line: the
/// operation reads the role through every write of it that had not seen the
/// operation, so a reduction concurrent with it counts. A channel's
/// operations lie outside what any Space-scope operation can see, and stand
/// as their losses' records in that channel say instead (see
/// [`channel_standing`]).
struct RoleView<'a> {
    operation_id: RoomOperationId,
    state: &'a ScopedSpaceState,
    operation: &'a RoomScopedOperationIdBody,
    /// Where the operation stands when it is an acceptance judging its
    /// invite's issuer (see [`RoleView::at_acceptance`]).
    acceptance: Option<ScopedSpacePlace>,
}

impl<'a> RoleView<'a> {
    fn new(state: &'a ScopedSpaceState, operation: &'a SignedRoomScopedOperation) -> Self {
        Self {
            operation_id: operation.unsigned.operation_id,
            state,
            operation: &operation.unsigned.id_body,
            acceptance: None,
        }
    }

    /// The view an acceptance judges its invite's issuer through (ADR 0055
    /// plan slice S39, decision 92 as amended 2026-11-12): a loss or role
    /// write counts there only when it lies in the acceptance's causal past,
    /// so a loss concurrent with the acceptance never voids it, however
    /// either is dated.
    fn at_acceptance(
        state: &'a ScopedSpaceState,
        acceptance: &'a SignedRoomScopedOperation,
    ) -> Self {
        Self {
            acceptance: Some(ScopedSpacePlace::of(state, acceptance)),
            ..Self::new(state, acceptance)
        }
    }

    /// Whether the revocation or role write at `place` counts here: its own
    /// author had not seen this operation, and at an acceptance it is one
    /// [`RoleView::at_acceptance`] counts.
    fn revoked_by(&self, place: &ScopedSpacePlace) -> bool {
        !place.has_seen_operation(self.operation)
            && self.acceptance.as_ref().is_none_or(|at| at.has_seen(place))
    }

    /// Whether an unassignment or Admin removal the fold knows of ends
    /// `grant` and takes it away here.
    fn removed(&self, grant: &ScopedRoleGrant) -> bool {
        self.state
            .known_removals()
            .any(|(_, removal)| removal.ends(grant) && self.revoked_by(&removal.place))
    }

    /// Whether a deletion of `role` takes it away here.
    fn deleted(&self, role: &ScopedRoleRecord) -> bool {
        role.deletions.values().any(|place| self.revoked_by(place))
    }

    /// `role`'s mask here: the one its writes that had not seen this
    /// operation resolve it to (see the type's documentation).
    fn role_mask(&self, role: &ScopedRoleRecord) -> RoomPermissions {
        let unseen: Vec<(RoomOperationId, &ScopedRoleWrite)> = role
            .writes
            .iter()
            .filter(|(id, write)| **id != self.operation_id && self.revoked_by(&write.place))
            .map(|(operation_id, write)| (*operation_id, write))
            .collect();
        frontier_mask(&unseen)
    }

    /// Every bit `role` gives here before any reduction: the masks of the
    /// writes it is read through (see [`RoleView::role_mask`]), united.
    fn role_mask_had(&self, role: &ScopedRoleRecord) -> RoomPermissions {
        role.writes
            .iter()
            .filter(|(id, write)| **id != self.operation_id && self.revoked_by(&write.place))
            .fold(RoomPermissions::NONE, |mask, (_, write)| {
                mask.union(write.permissions)
            })
    }
}

/// Every account's sources of permission and the losses that took them (ADR
/// 0055 plan slice S34a, owner decision 33): what judging an operation in a
/// channel against its author's losses reads, instead of walking causal
/// history. Built at most once for each state the fold reaches
/// ([`LossIndexCache`]) from the membership incarnations, role definitions,
/// role and Admin grants and unbans admitted so far -- grants give their bits
/// from their admission on -- and from the denials, role updates, role
/// deletions and removals the previous governance pass admitted, as the
/// channel records that judge them are (see [`admit_enforcing`]). A channel
/// is judged against no loss the current pass admits: a record may follow
/// the very operations it keeps, which must be admitted before it, so an
/// operation weighed against a loss whose record the pass had not admitted
/// yet would wait for a record that waits for it. Every pass thereby judges
/// a channel against fixed losses, and once the phase settles they are the
/// ones it admitted. Channel access revocations (plan slice S34c) count the
/// same way: the ones the previous pass admitted, each a loss of its grant's
/// access for every subject of the grant.
#[derive(Debug)]
struct ScopedLossIndex {
    everyone_standing: RoomPermissions,
    everyone_had: RoomPermissions,
    everyone_losses: Vec<GrantLoss>,
    overrides: BTreeMap<
        (RoomChannelId, RoomPermissionOverrideTarget),
        super::judge::PermissionOverrideLayer,
    >,
    accounts: BTreeMap<AccountId, AccountLosses>,
    /// Each channel access grant to the revocations of it the previous pass
    /// admitted.
    grant_revocations: BTreeMap<RoomOperationId, Vec<RoomOperationId>>,
}

impl Default for ScopedLossIndex {
    fn default() -> Self {
        Self {
            everyone_standing: RoomPermissions::NONE,
            everyone_had: RoomPermissions::NONE,
            everyone_losses: Vec::new(),
            overrides: BTreeMap::new(),
            accounts: BTreeMap::new(),
            grant_revocations: BTreeMap::new(),
        }
    }
}

/// One account's sources of permission and their losses (see
/// [`ScopedLossIndex`]).
#[derive(Debug, Default)]
struct AccountLosses {
    /// Each membership incarnation with effect, to every denial that takes
    /// it: each one that ended it and, while none did, each ban of the
    /// account in force.
    incarnations: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    /// Each denial of the account, to the incarnations it takes.
    denials: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    /// Each role assignment and Admin appointment of the account with
    /// effect, by its own operation id.
    grants: BTreeMap<RoomOperationId, GrantLosses>,
    /// Each channel access revocation of a grant that gave the account
    /// access (ADR 0055 plan slice S34c), to the channel it takes access in
    /// and the incarnations it took access from.
    access: BTreeMap<RoomOperationId, AccessLoss>,
}

/// One channel access revocation as a loss of one account (see
/// [`AccountLosses::access`]).
#[derive(Debug)]
struct AccessLoss {
    incarnations: BTreeSet<RoomOperationId>,
}

impl AccountLosses {
    /// The incarnations whose standing `revocation_id` takes from the
    /// account: the ones a denial takes, those of the grants a role or Admin
    /// loss takes, or those a revoked channel access grant gave access.
    fn taken_incarnations(&self, revocation_id: RoomOperationId) -> BTreeSet<RoomOperationId> {
        if let Some(taken) = self.denials.get(&revocation_id) {
            return taken.clone();
        }
        if let Some(loss) = self.access.get(&revocation_id) {
            return loss.incarnations.clone();
        }
        self.grants
            .values()
            .filter(|grant| {
                grant
                    .losses
                    .iter()
                    .any(|loss| loss.revocation_id == revocation_id)
            })
            .map(|grant| grant.membership_operation_id)
            .collect()
    }

    /// Every bit the account ever held: `default` and every grant's.
    fn had(&self, default: RoomPermissions) -> RoomPermissions {
        self.grants
            .values()
            .fold(default, |had, grant| had.union(grant.had))
    }
}

/// One role's writes and deletions, as grants of it lose bits to them (see
/// [`ScopedLossIndex`]).
struct RoleLosses {
    standing: RoomPermissions,
    had: RoomPermissions,
    deletions: Vec<(RoomOperationId, ScopedSpacePlace)>,
    reductions: Vec<RoleReduction>,
}

/// One update of a role that dropped bits of the mask it had seen, and the
/// ones of them no later write of the role gives again (`restored_by`
/// `None`) or that one write gave back first (ADR 0066).
struct RoleReduction {
    update_id: RoomOperationId,
    bits: RoomPermissions,
    restored_by: Option<RoomOperationId>,
    place: ScopedSpacePlace,
}

impl RoleLosses {
    fn of(role: &ScopedRoleRecord) -> Self {
        let writes: Vec<(RoomOperationId, &ScopedRoleWrite)> = role
            .writes
            .iter()
            .map(|(operation_id, write)| (*operation_id, write))
            .collect();
        let by_id: BTreeMap<RoomOperationId, &ScopedRoleWrite> = writes.iter().copied().collect();
        let reductions = writes
            .iter()
            .flat_map(|(update_id, update)| {
                let later: Vec<_> = writes
                    .iter()
                    .filter(|(other_id, other)| {
                        other_id != update_id && other.place.has_seen(&update.place)
                    })
                    .map(|(other_id, other)| {
                        (
                            *other_id,
                            other.place.created_at_ms,
                            *other_id,
                            other.permissions,
                        )
                    })
                    .collect();
                super::judge::split_restored(update.removed, &later, |a, b| {
                    by_id[&a].place.has_seen(&by_id[&b].place)
                })
                .into_iter()
                .map(|(restored_by, bits)| RoleReduction {
                    update_id: *update_id,
                    bits,
                    restored_by,
                    place: update.place.clone(),
                })
            })
            .collect();
        Self {
            standing: frontier_mask(&writes),
            had: writes
                .iter()
                .fold(RoomPermissions::NONE, |mask, (_, write)| {
                    mask.union(write.permissions)
                }),
            deletions: role
                .deletions
                .iter()
                .map(|(deletion_id, place)| (*deletion_id, place.clone()))
                .collect(),
            reductions,
        }
    }
}

impl ScopedLossIndex {
    fn build(state: &ScopedSpaceState) -> Self {
        let enforced = &state.enforced;
        let mut accounts: BTreeMap<AccountId, AccountLosses> = BTreeMap::new();
        for (founding, account_id) in &state.incarnations {
            accounts
                .entry(*account_id)
                .or_default()
                .incarnations
                .insert(*founding, BTreeSet::new());
        }
        let denials = &enforced.denials;
        for (denial_id, denial) in denials {
            let account = accounts.entry(denial.subject_account_id).or_default();
            for founding in &denial.ended {
                if let Some(enders) = account.incarnations.get_mut(founding) {
                    enders.insert(*denial_id);
                }
            }
            account.denials.insert(*denial_id, denial.ended.clone());
        }
        // A ban in force also takes every incarnation of its subject that no
        // denial ended.
        let unended: BTreeMap<AccountId, Vec<RoomOperationId>> = accounts
            .iter()
            .map(|(account_id, losses)| {
                let founded = losses
                    .incarnations
                    .iter()
                    .filter(|(_, enders)| enders.is_empty())
                    .map(|(founding, _)| *founding)
                    .collect();
                (*account_id, founded)
            })
            .collect();
        for (denial_id, denial) in denials {
            let in_force = denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
                && !state.unbans.contains_key(denial_id);
            if !in_force {
                continue;
            }
            let subject = denial.subject_account_id;
            let (Some(account), Some(founded)) =
                (accounts.get_mut(&subject), unended.get(&subject))
            else {
                continue;
            };
            for founding in founded {
                if let Some(enders) = account.incarnations.get_mut(founding) {
                    enders.insert(*denial_id);
                }
                account
                    .denials
                    .entry(*denial_id)
                    .or_default()
                    .insert(*founding);
            }
        }

        // A role gives its definition's bits from the definition's admission
        // on; its updates and deletions count as the losses above do.
        let roles: BTreeMap<RoomOperationId, RoleLosses> = state
            .roles
            .iter()
            .filter_map(|(role_id, role)| {
                let definition = role.writes.get(role_id)?;
                let mut known = ScopedRoleRecord {
                    writes: BTreeMap::from([(*role_id, definition.clone())]),
                    deletions: BTreeMap::new(),
                };
                if let Some(changes) = enforced.roles.get(role_id) {
                    known.writes.extend(changes.writes.clone());
                    known.deletions.extend(changes.deletions.clone());
                }
                Some((*role_id, RoleLosses::of(&known)))
            })
            .collect();
        for (grant_id, grant) in &state.role_grants {
            let Some(account) = accounts.get_mut(&grant.account_id) else {
                continue;
            };
            let enders: Vec<&ScopedSpaceDenial> = account
                .incarnations
                .get(&grant.membership_operation_id)
                .into_iter()
                .flatten()
                .filter_map(|denial_id| denials.get(denial_id))
                .collect();
            // A loss takes the grant only while it stands at the loss: the
            // grant does not follow it, and no denial it had seen took the
            // grant's incarnation.
            let stands_at = |place: &ScopedSpacePlace| {
                !grant.place.has_seen(place)
                    && !enders.iter().any(|denial| place.has_seen(&denial.place))
            };
            let mut losses = Vec::new();
            for (removal_id, removal) in &enforced.role_removals {
                if removal.ends(grant) && stands_at(&removal.place) {
                    losses.push(GrantLoss {
                        revocation_id: *removal_id,
                        bits: RoomPermissions::ALL_ASSIGNABLE,
                        reduction: false,
                        restored_by: None,
                    });
                }
            }
            let (standing, had) = match grant.role_id {
                None => (
                    RoomPermissions::ALL_ASSIGNABLE,
                    RoomPermissions::ALL_ASSIGNABLE,
                ),
                Some(role_id) => {
                    let Some(role) = roles.get(&role_id) else {
                        continue;
                    };
                    for (deletion_id, place) in &role.deletions {
                        if stands_at(place) {
                            losses.push(GrantLoss {
                                revocation_id: *deletion_id,
                                bits: RoomPermissions::ALL_ASSIGNABLE,
                                reduction: false,
                                restored_by: None,
                            });
                        }
                    }
                    for reduction in &role.reductions {
                        if stands_at(&reduction.place) {
                            losses.push(GrantLoss {
                                revocation_id: reduction.update_id,
                                bits: reduction.bits,
                                reduction: true,
                                restored_by: reduction.restored_by,
                            });
                        }
                    }
                    (role.standing, role.had)
                }
            };
            account.grants.insert(
                *grant_id,
                GrantLosses {
                    grant_operation_id: *grant_id,
                    role_id: grant.role_id,
                    membership_operation_id: grant.membership_operation_id,
                    standing,
                    had,
                    losses,
                },
            );
        }

        // An ownership a transfer took counts as an Admin appointment of the
        // incarnation it was held under that the transfer removed (ADR 0055
        // plan slice S38).
        let chain = state.ownership_chain(enforced.transfers.iter());
        for pair in chain.windows(2) {
            let (held, taker) = (&pair[0], &pair[1]);
            let Some(account) = accounts.get_mut(&held.owner) else {
                continue;
            };
            account.grants.insert(
                held.record,
                GrantLosses {
                    grant_operation_id: held.record,
                    role_id: None,
                    membership_operation_id: held.membership_operation_id,
                    standing: RoomPermissions::ALL_ASSIGNABLE,
                    had: RoomPermissions::ALL_ASSIGNABLE,
                    losses: vec![GrantLoss {
                        revocation_id: taker.record,
                        bits: RoomPermissions::ALL_ASSIGNABLE,
                        reduction: false,
                        restored_by: None,
                    }],
                },
            );
        }

        // A channel access revocation takes its grant's access from every
        // incarnation the grant reached: a member grant's, those assigned a
        // role grant's role, and every one for a grant to everyone -- but the
        // owner's, which reads every channel whatever a grant says.
        let owner = state.enforced_owner().map(|(owner, _)| owner);
        let mut grant_revocations: BTreeMap<RoomOperationId, Vec<RoomOperationId>> =
            BTreeMap::new();
        for (revocation_id, revocation) in &enforced.access_revocations {
            grant_revocations
                .entry(revocation.grant_operation_id)
                .or_default()
                .push(*revocation_id);
            let reached: Vec<(AccountId, RoomOperationId)> = match revocation.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } => vec![(account_id, membership_operation_id)],
                RoomChannelAccessGrantee::Role { role_id } => state
                    .role_grants
                    .values()
                    .filter(|grant| grant.role_id == Some(role_id))
                    .map(|grant| (grant.account_id, grant.membership_operation_id))
                    .collect(),
                RoomChannelAccessGrantee::Everyone => accounts
                    .iter()
                    .flat_map(|(account_id, losses)| {
                        losses
                            .incarnations
                            .keys()
                            .map(move |founding| (*account_id, *founding))
                    })
                    .collect(),
            };
            for (account_id, founding) in reached {
                if Some(account_id) == owner {
                    continue;
                }
                let Some(account) = accounts.get_mut(&account_id) else {
                    continue;
                };
                account
                    .access
                    .entry(*revocation_id)
                    .or_insert_with(|| AccessLoss {
                        incarnations: BTreeSet::new(),
                    })
                    .incarnations
                    .insert(founding);
            }
        }
        let genesis = state
            .default_member_permissions()
            .unwrap_or(RoomPermissions::NONE);
        let (everyone_standing, everyone_had, everyone_losses) =
            everyone_layer(&enforced.everyone_writes, genesis);
        let overrides = enforced
            .override_writes
            .iter()
            .map(|(target, writes)| {
                let mut layer = override_layer(writes);
                layer.active = match target.1 {
                    RoomPermissionOverrideTarget::Role { role_id } => state
                        .known_role(role_id)
                        .is_some_and(|role| role.deletions.is_empty()),
                    RoomPermissionOverrideTarget::Everyone => true,
                    RoomPermissionOverrideTarget::Unknown { .. } => false,
                };
                (*target, layer)
            })
            .collect();
        Self {
            accounts,
            grant_revocations,
            everyone_standing,
            everyone_had,
            everyone_losses,
            overrides,
        }
    }
}

/// A [`ScopedLossIndex`] built at most once for one state (ADR 0055 plan
/// slice S34a): every change to the governance it reads starts an empty one
/// ([`apply_admitted_governance`]). Derived data, so it takes no part in
/// comparing states, and a clone starts empty; a state continued without any
/// governance change shares its predecessor's ([`Self::carried`]).
#[derive(Default)]
struct LossIndexCache(OnceLock<Arc<ScopedLossIndex>>);

impl LossIndexCache {
    fn get_or_build(&self, state: &ScopedSpaceState) -> &ScopedLossIndex {
        self.0
            .get_or_init(|| Arc::new(ScopedLossIndex::build(state)))
    }

    /// This cache's index, if built, for a state that continues this one
    /// with no governance change (ADR 0055 plan slice P2: see
    /// [`continue_fold`]): the index reads only
    /// governance, so it holds for that state too, and an extension no
    /// longer rebuilds it -- a cost that grew with the member count.
    fn carried(&self) -> Self {
        match self.0.get() {
            Some(index) => Self(OnceLock::from(Arc::clone(index))),
            None => Self::default(),
        }
    }
}

impl Clone for LossIndexCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for LossIndexCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for LossIndexCache {}

impl fmt::Debug for LossIndexCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LossIndexCache")
    }
}

/// Today's fold as the content judge reads it (ADR 0055 plan slice S46b):
/// the losses the fold's last governance pass enforced (see
/// [`ScopedLossIndex`]), which at the end of a fold are its final ones.
impl GovernanceView for ScopedSpaceState {
    fn owner(&self) -> Option<(AccountId, RoomOperationId)> {
        self.enforced_owner()
    }

    fn default_mask(&self) -> RoomPermissions {
        self.default_member_permissions()
            .unwrap_or(RoomPermissions::NONE)
    }

    fn everyone_permissions(&self) -> super::judge::PermissionLayer<'_> {
        let index = self.loss_index();
        super::judge::PermissionLayer {
            standing: index.everyone_standing,
            had: index.everyone_had,
            losses: &index.everyone_losses,
        }
    }

    fn channel_permission_override(
        &self,
        channel: RoomChannelId,
        target: RoomPermissionOverrideTarget,
    ) -> Option<&super::judge::PermissionOverrideLayer> {
        self.loss_index().overrides.get(&(channel, target))
    }

    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channel_type(channel_id)
    }

    fn channel_expressions(&self, channel_id: RoomChannelId) -> bool {
        self.channel(channel_id)
            .is_some_and(|channel| channel.expressions)
    }

    fn account_incarnations(&self, account_id: AccountId) -> impl Iterator<Item = RoomOperationId> {
        self.loss_index()
            .accounts
            .get(&account_id)
            .into_iter()
            .flat_map(|losses| losses.incarnations.keys().copied())
    }

    fn incarnation_effective(&self, account_id: AccountId, membership: RoomOperationId) -> bool {
        self.incarnations.get(&membership) == Some(&account_id)
    }

    fn incarnation_denials(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = RoomOperationId> {
        self.loss_index()
            .accounts
            .get(&account_id)
            .and_then(|losses| losses.incarnations.get(&membership))
            .into_iter()
            .flatten()
            .copied()
    }

    fn incarnation_grants(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = &GrantLosses> {
        self.loss_index()
            .accounts
            .get(&account_id)
            .into_iter()
            .flat_map(|losses| losses.grants.values())
            .filter(move |grant| grant.membership_operation_id == membership)
    }

    /// The incarnation's sources of access (ADR 0055 plan slice S34c, owner
    /// decision 32): an Admin appointment of it, which reads and writes and
    /// which an Admin removal takes; a member grant naming it; a role grant
    /// for each assignment of its role to it, which a revocation of the
    /// grant takes, and so does the assignment's unassignment or the role's
    /// deletion; and a grant to everyone. A revocation of a grant takes that
    /// grant's source. Grants give access from their admission on; losses
    /// count as the previous pass admitted them (see [`ScopedLossIndex`]).
    fn access_sources(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> Vec<AccessSource> {
        let index = self.loss_index();
        let revocations_of = |grant_id: &RoomOperationId| -> Vec<RoomOperationId> {
            index
                .grant_revocations
                .get(grant_id)
                .cloned()
                .unwrap_or_default()
        };
        let assignments: Vec<&GrantLosses> =
            self.incarnation_grants(account_id, membership).collect();
        let mut sources: Vec<AccessSource> = assignments
            .iter()
            .filter(|grant| grant.role_id.is_none())
            .map(|appointment| AccessSource {
                level: AccessLevel::Write,
                losses: appointment
                    .losses
                    .iter()
                    .map(|loss| loss.revocation_id)
                    .collect(),
                granted_by: vec![appointment.grant_operation_id],
            })
            .collect();
        let member = RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id: membership,
        };
        let member_grants = self
            .channel_access_grants
            .get(&(channel_id, account_id))
            .into_iter()
            .flatten();
        let shared_grants = self
            .shared_access_grants
            .get(&channel_id)
            .into_iter()
            .flatten();
        for grant_id in member_grants.chain(shared_grants) {
            let Some(grant) = self.access_grants.get(grant_id) else {
                continue;
            };
            let level = AccessLevel::of(grant.mode);
            match grant.grantee {
                RoomChannelAccessGrantee::Role { role_id } => {
                    let holders = assignments
                        .iter()
                        .filter(|assignment| assignment.role_id == Some(role_id));
                    for assignment in holders {
                        let mut losses = revocations_of(grant_id);
                        let removals = assignment.losses.iter().filter(|loss| !loss.reduction);
                        losses.extend(removals.map(|loss| loss.revocation_id));
                        sources.push(AccessSource {
                            level,
                            losses,
                            granted_by: vec![*grant_id, assignment.grant_operation_id],
                        });
                    }
                }
                RoomChannelAccessGrantee::Everyone => sources.push(AccessSource {
                    level,
                    losses: revocations_of(grant_id),
                    granted_by: vec![*grant_id],
                }),
                grantee if grantee == member => sources.push(AccessSource {
                    level,
                    losses: revocations_of(grant_id),
                    granted_by: vec![*grant_id],
                }),
                RoomChannelAccessGrantee::Member { .. } => {}
            }
        }
        sources
    }

    fn ineffective_access_grant(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        has_ineffective_access_grant(self, channel_id, account_id, membership)
    }

    fn record_created_at(&self, operation_id: RoomOperationId) -> Option<u64> {
        self.admitted
            .get(&operation_id)
            .map(|operation| operation.unsigned.id_body.created_at_ms)
    }
}

/// Where one channel-scope operation sits: its signed time, what a loss's
/// window judges (ADR 0066).
struct ChainPosition {
    created_at_ms: u64,
    /// The Space heads a channel-scope record's anchor names.
    anchor_heads: Vec<RoomOperationId>,
}

impl ChainPosition {
    fn of(operation: &SignedRoomScopedOperation) -> Self {
        let body = &operation.unsigned.id_body;
        let anchor_heads = body
            .scope
            .channel_id
            .and_then(|_| decode_governance_record_body(body.operation_body.as_slice()).ok())
            .and_then(|record| record.action.ext.anchor)
            .map(|anchor| anchor.space.into_inner())
            .unwrap_or_default();
        Self {
            created_at_ms: body.created_at_ms,
            anchor_heads,
        }
    }

    /// How the loss `revocation_id` judges this position (ADR 0066): a
    /// record whose anchor already holds the loss had seen it (review
    /// G1(d)), else by the signed times.
    fn verdict(&self, state: &ScopedSpaceState, revocation_id: RoomOperationId) -> RecordVerdict {
        let Some(loss) = state.admitted.get(&revocation_id) else {
            return RecordVerdict::Missing;
        };
        if self.anchor_heads.iter().any(|head| {
            *head == revocation_id
                || state
                    .admitted
                    .get(head)
                    .is_some_and(|head| causal_past(state, head).contains(&revocation_id))
        }) {
            return RecordVerdict::Cuts;
        }
        if crate::scoped_space::judge::loss_refuses(
            loss.unsigned.id_body.created_at_ms,
            self.created_at_ms,
        ) {
            RecordVerdict::Cuts
        } else {
            RecordVerdict::Keeps
        }
    }
}

/// How `operation`'s author, other than the owner, stands in `channel_id`'s
/// authority scope at the operation's own position (ADR 0055 plan slice
/// S34a, owner decision 33; see "Losses in channels" in the module
/// documentation).
///
/// A denial whose record here cuts the operation ends its membership, unless
/// the operation follows that record, which only a member again after the
/// denial authors: the incarnations the denial took are then behind it. Of
/// its other incarnations with effect, one each of whose denials has a record
/// here keeping the operation -- or that no denial took -- holds for sure, and
/// one a denial without a record here took holds only within reach, since
/// that record, once it arrives, may cut it. Its permission is then the
/// Space's default member mask and what the role and Admin grants of the
/// incarnations it holds give it there ([`GrantLosses::bits`]), and its
/// access to the channel what the sources of those incarnations give it
/// there (plan slice S34c; see [`GovernanceView::access_sources`]).
fn channel_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
) -> Standing {
    let Some(genesis) = state.genesis.as_ref() else {
        return Standing::NONE;
    };
    let default = genesis.default_member_permissions;
    let author = operation.unsigned.id_body.author_account_id;
    let index = state.loss_index();
    let Some(losses) = index
        .accounts
        .get(&author)
        .filter(|losses| !losses.incarnations.is_empty())
    else {
        // What rests on a join without effect has none either, whatever it
        // needs.
        return if joined_without_effect(state, author) {
            Standing {
                access: ChannelAccess {
                    had: AccessLevel::Write,
                    ..ChannelAccess::NONE
                },
                ..Standing::settled(
                    None,
                    Some(default),
                    ScopedRejectReason::IneffectiveReference,
                )
            }
        } else {
            Standing::NONE
        };
    };
    let position = ChainPosition::of(operation);
    let verdict = |revocation_id: RoomOperationId| position.verdict(state, revocation_id);
    let access_of = |founding: RoomOperationId| {
        // A channel-scope record rests on the grants in its causal past,
        // as the governance evaluator judges it; only lane content reads a
        // grant's time (ADR 0066).
        channel_access(
            &state.access_sources(channel_id, author, founding),
            &verdict,
            &|_| true,
        )
    };
    let lost = || {
        let mut access = ChannelAccess::NONE;
        for founding in losses.incarnations.keys() {
            access.had = access.had.max(access_of(*founding).had);
        }
        Standing {
            access,
            ..Standing::settled(
                None,
                Some(losses.had(default)),
                ScopedRejectReason::AfterDenialCutoff,
            )
        }
    };
    if losses
        .denials
        .iter()
        .any(|(denial_id, taken)| !taken.is_empty() && verdict(*denial_id) == RecordVerdict::Cuts)
    {
        return lost();
    }
    let held: BTreeMap<RoomOperationId, bool> = losses
        .incarnations
        .iter()
        .map(|(founding, denials)| {
            let sure = denials
                .iter()
                .all(|denial_id| verdict(*denial_id) == RecordVerdict::Keeps);
            (*founding, sure)
        })
        .collect();
    if held.is_empty() {
        return lost();
    }
    let member = held.values().any(|sure| *sure);
    // ADR 0066: a write that gave back what a reduction took reaches this
    // record as a grant would, by its signed time.
    let reaches = |restore_id: RoomOperationId| {
        state
            .record_created_at(restore_id)
            .is_some_and(|created_at_ms| {
                super::judge::grant_before_ms(created_at_ms)
                    .is_none_or(|before| position.created_at_ms > before)
            })
    };
    let everyone = state.everyone_permissions();
    let bits = everyone.bits(&verdict, &reaches);
    let (mut kept, mut reach, mut had) = (bits.kept, bits.reach, everyone.had);
    let owned = state
        .enforced_owner()
        .is_some_and(|(owner, membership)| owner == author && held.contains_key(&membership));
    let mut kept_admin = owned;
    let mut reach_admin = owned;
    if owned {
        kept = RoomPermissions::ALL_ASSIGNABLE;
        reach = kept;
        had = kept;
    }
    for grant in losses.grants.values() {
        let Some(sure) = held.get(&grant.membership_operation_id) else {
            continue;
        };
        let bits = grant.bits(&verdict, &reaches);
        if *sure {
            kept = kept.union(bits.kept);
        }
        reach = reach.union(bits.reach);
        had = had.union(grant.had);
        if grant.role_id.is_none() {
            kept_admin |= *sure && bits.kept.contains(RoomPermissions::ALL_ASSIGNABLE);
            reach_admin |= bits.reach.contains(RoomPermissions::ALL_ASSIGNABLE);
        }
    }
    if let Some(layer) =
        state.channel_permission_override(channel_id, RoomPermissionOverrideTarget::Everyone)
    {
        let (ak, ar, dk, dr) = layer.at(&verdict, &reaches);
        if !kept_admin {
            kept = kept.difference(dk).union(ak);
        }
        if !reach_admin {
            reach = reach.difference(dr).union(ar);
        }
        had = had.union(layer.had_allow);
    }
    let (mut ak, mut ar, mut dk, mut dr) = (
        RoomPermissions::NONE,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
    );
    for grant in losses.grants.values() {
        let Some(role_id) = grant.role_id else {
            continue;
        };
        let Some(sure) = held.get(&grant.membership_operation_id) else {
            continue;
        };
        let role_kept = *sure
            && grant
                .losses
                .iter()
                .filter(|loss| !loss.reduction)
                .all(|loss| verdict(loss.revocation_id) == RecordVerdict::Keeps);
        let role_reach = grant
            .losses
            .iter()
            .filter(|loss| !loss.reduction)
            .all(|loss| verdict(loss.revocation_id) != RecordVerdict::Cuts);
        if let Some(layer) = state
            .channel_permission_override(channel_id, RoomPermissionOverrideTarget::Role { role_id })
        {
            let (a, b, c, d) = layer.at(&verdict, &reaches);
            if role_kept {
                ak = ak.union(a);
                dr = dr.union(d);
            }
            if role_reach {
                ar = ar.union(b);
                dk = dk.union(c);
            }
            had = had.union(layer.had_allow);
        }
    }
    if !kept_admin {
        kept = kept.difference(dk).union(ak);
    }
    if !reach_admin {
        reach = reach.difference(dr).union(ar);
    }
    let mut access = ChannelAccess::NONE;
    for (founding, sure) in &held {
        access.absorb(access_of(*founding), *sure);
    }
    Standing {
        kept: member.then_some(kept),
        reach: Some(reach),
        had: Some(had),
        lost: ScopedRejectReason::PermissionRevoked,
        access,
    }
}

/// Whether the operation at `place` had seen an effective grant of `role_id`
/// (`None` for an Admin appointment) to `account`, and neither a removal
/// ending it nor a denial ending its incarnation (ADR 0055 plan slice S33a):
/// the standing an operation acting on `account` is judged against.
fn grant_seen_at(
    state: &ScopedSpaceState,
    place: &ScopedSpacePlace,
    role_id: Option<RoomOperationId>,
    account: AccountId,
) -> bool {
    let ended: BTreeSet<RoomOperationId> = state
        .denials_of(account)
        .into_iter()
        .filter(|(denial_id, _)| {
            state
                .admitted
                .get(denial_id)
                .is_some_and(|denial| place.has_seen_operation(&denial.unsigned.id_body))
        })
        .flat_map(|(_, denial)| denial.ended.iter().copied())
        .collect();
    state.role_grants.values().any(|grant| {
        grant.role_id == role_id
            && grant.account_id == account
            && !ended.contains(&grant.membership_operation_id)
            && place.has_seen(&grant.place)
            && !state
                .role_removals
                .values()
                .any(|removal| removal.ends(grant) && place.has_seen(&removal.place))
    })
}

/// Whether `account` is an Admin to the operation at `place` acting on it
/// (ADR 0055 plan slice S33a, owner decision 30): whether that operation had
/// seen an Admin appointment of it and nothing that ended the appointment
/// (see [`grant_seen_at`]). An Admin appointed concurrently with the
/// operation is none to it, as a revoke beats a concurrent grant.
fn admin_seen_at(state: &ScopedSpaceState, place: &ScopedSpacePlace, account: AccountId) -> bool {
    grant_seen_at(state, place, None, account)
}

/// Whether an Admin appointment of `account` with effect races the denial or
/// purge at `place`: neither had seen the other (adversarial review
/// 2026-11-12, G1), as the evaluator's `Ctx::admin_racing` reads it: one the
/// fold applied so far, or one the previous pass did (see
/// [`admit_enforcing`]), since canonical order may fold the appointment
/// after the record it races.
fn admin_racing_at(state: &ScopedSpaceState, place: &ScopedSpacePlace, account: AccountId) -> bool {
    let enforced = state.enforced.appointments.values();
    state.role_grants.values().chain(enforced).any(|grant| {
        grant.role_id.is_none()
            && grant.account_id == account
            && !place.has_seen(&grant.place)
            && !grant.place.has_seen(place)
    })
}

/// An issuer's Admin class at its position, kept against concurrent removals.
/// The class comes from an appointment, never from a role's permission mask.
fn author_is_admin(state: &ScopedSpaceState, operation: &SignedRoomScopedOperation) -> bool {
    let MembershipAt::Member(ended) = membership_at(state, operation) else {
        return false;
    };
    let author = operation.unsigned.id_body.author_account_id;
    let place = ScopedSpacePlace::of(state, operation);
    let view = RoleView::new(state, operation);
    state.role_grants.values().any(|grant| {
        grant.role_id.is_none()
            && grant.account_id == author
            && !ended.contains(&grant.membership_operation_id)
            && place.has_seen(&grant.place)
            && !view.removed(grant)
    })
}

/// Whether an unassignment of `role_id` (an Admin removal for `None`) from
/// `account` the fold knows of is concurrent with the addition at `place`:
/// neither had seen the other, and removal beats a concurrent addition (ADR
/// 0055 plan slice S33a, owner decision 30).
fn removed_concurrently(
    state: &ScopedSpaceState,
    place: &ScopedSpacePlace,
    role_id: Option<RoomOperationId>,
    account: AccountId,
) -> bool {
    state.known_removals().any(|(_, removal)| {
        removal.role_id == role_id
            && removal.account_id == account
            && !place.has_seen(&removal.place)
            && !removal.place.has_seen(place)
    })
}

/// Every Space-scope chain in `operation`'s causal past, to the highest
/// `author_seq` of it there (see [`ScopedSpacePlace`]).
fn space_positions(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> BTreeMap<SpaceChain, u64> {
    let mut positions = BTreeMap::new();
    for ancestor_id in causal_past(state, operation) {
        let Some(ancestor) = state.admitted.get(&ancestor_id) else {
            continue;
        };
        let ancestor = &ancestor.unsigned.id_body;
        if ancestor.scope.kind != RoomScopeKind::SPACE_GOVERNANCE {
            continue;
        }
        let position = positions.entry(space_chain(ancestor)).or_insert(0);
        *position = ancestor.author_seq.max(*position);
    }
    positions
}

/// `body`'s author chain.
fn space_chain(body: &RoomScopedOperationIdBody) -> SpaceChain {
    (
        body.author_account_id,
        body.author_device_id,
        body.author_device_generation,
    )
}

/// Whether `positions` hold `chain` at `author_seq` or beyond.
fn holds_position(
    positions: &BTreeMap<SpaceChain, u64>,
    chain: SpaceChain,
    author_seq: u64,
) -> bool {
    positions
        .get(&chain)
        .is_some_and(|position| author_seq <= *position)
}

/// Whether `account_id` joined only through a membership that has no effect
/// (ADR 0055 owner decision 28): an admitted acceptance of its own that a
/// denial or a join refusal left without effect.
fn joined_without_effect(state: &ScopedSpaceState, account_id: AccountId) -> bool {
    state.ineffective.keys().any(|operation_id| {
        state
            .admitted
            .get(operation_id)
            .is_some_and(|operation| is_acceptance_of(operation, account_id))
    })
}

/// Whether `operation` is a `TARGET_INVITE_ACCEPTED` by which `account_id`
/// joined, with effect or without: one of its membership incarnations.
fn is_acceptance_of(operation: &SignedRoomScopedOperation, account_id: AccountId) -> bool {
    matches!(
        decode_room_scoped_control_action(operation),
        Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(acceptance))
            if acceptance.target_account_id == account_id
    )
}

/// Every admitted operation in `operation`'s causal past, through direct
/// dependencies only (its previous operation and causal parents, then
/// theirs): a dependency is admitted before anything naming it, so the walk
/// never needs an operation that is not.
fn causal_past(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> BTreeSet<RoomOperationId> {
    let mut past = BTreeSet::new();
    let mut frontier = direct_dependencies(operation);
    while let Some(operation_id) = frontier.pop() {
        if !past.insert(operation_id) {
            continue;
        }
        if let Some(ancestor) = state.admitted.get(&operation_id) {
            frontier.extend(direct_dependencies(ancestor));
        }
    }
    past
}

/// Of `targets`, the admitted operations in `operation`'s causal past: the
/// walk [`causal_past`] takes, down each device's own chain first, stopping
/// once it has met every target.
fn reached_in_causal_past(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    targets: &BTreeSet<RoomOperationId>,
) -> BTreeSet<RoomOperationId> {
    let mut reached = BTreeSet::new();
    let mut walked = BTreeSet::new();
    let mut frontier = direct_dependencies(operation);
    while reached.len() < targets.len() {
        let Some(operation_id) = frontier.pop() else {
            break;
        };
        if !walked.insert(operation_id) {
            continue;
        }
        if targets.contains(&operation_id) {
            reached.insert(operation_id);
        }
        if let Some(ancestor) = state.admitted.get(&operation_id) {
            frontier.extend(direct_dependencies(ancestor));
        }
    }
    reached
}

fn direct_dependencies(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut dependencies = body.causal_parents.as_slice().to_vec();
    dependencies.extend(body.previous_operation_id);
    dependencies
}

/// The tops of `subject`'s chains in `operation`'s own scope in its causal
/// past, by (device, generation): what a denial had seen of them.
fn subject_space_tops(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    subject: AccountId,
) -> BTreeMap<(DeviceId, u32), u64> {
    let scope = operation.unsigned.id_body.scope;
    let mut tops: BTreeMap<(DeviceId, u32), u64> = BTreeMap::new();
    for ancestor_id in causal_past(state, operation) {
        let Some(ancestor) = state.admitted.get(&ancestor_id) else {
            continue;
        };
        let body = &ancestor.unsigned.id_body;
        if body.author_account_id != subject || body.scope != scope {
            continue;
        }
        let top = tops
            .entry((body.author_device_id, body.author_device_generation))
            .or_default();
        *top = (*top).max(body.author_seq);
    }
    tops
}

/// Whether `membership` founds a membership incarnation of `account_id`,
/// ended or not, with effect or without (ADR 0055 plan slice S34b): the
/// Space genesis for the owner, an admitted `TARGET_INVITE_ACCEPTED` of its
/// own for anyone else. What a writer lane and a sealed key name.
fn is_incarnation_of(
    state: &ScopedSpaceState,
    membership: RoomOperationId,
    account_id: AccountId,
) -> bool {
    if state.incarnations.get(&membership) == Some(&account_id) {
        return true;
    }
    state.ineffective.contains_key(&membership)
        && state
            .admitted
            .get(&membership)
            .is_some_and(|founding| is_acceptance_of(founding, account_id))
}

/// Whether a member grant admitted without effect names `membership`, an
/// incarnation of `account_id`, in `channel_id` (ADR 0055 plan slices S34b
/// and S34c): the only access a lane of that incarnation there could have
/// had, when nothing else gives it any.
fn has_ineffective_access_grant(
    state: &ScopedSpaceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
    membership: RoomOperationId,
) -> bool {
    let member = RoomChannelAccessGrantee::Member {
        account_id,
        membership_operation_id: membership,
    };
    state.ineffective.keys().any(|operation_id| {
        state.admitted.get(operation_id).is_some_and(|operation| {
            let body = &operation.unsigned.id_body;
            body.operation_kind == RoomOperationKind::GOVERNANCE
                && body.scope.channel_id == Some(channel_id)
                && matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action))
                        if action.grantee == member
                )
        })
    })
}

/// A kick (`GRANT_REVOKED`), ban (`ACCOUNT_BANNED`) or leave (`MEMBER_LEFT`)
/// in the Space scope (ADR 0055 owner decision 28).
///
/// A kick or ban is authored by someone other than its subject, a leave by
/// its subject ([`validate_scoped_denial_context`]); one of an owner it faces
/// has no effect (plan slice S38, see [`ScopedSpaceState::owner_facing`]). A
/// kick or leave names one of its
/// subject's membership incarnations -- `Pending` until that acceptance is
/// admitted, the genesis for the founder -- and ends exactly that one; a ban
/// names none (see [`ScopedSpaceDenial::ended`]).
/// The cutoffs must keep every Space-scope operation of the subject in the
/// denial's own causal past. A kick needs `kick`, a ban `ban`, and a leave
/// only its author's membership at that position; a denial whose author lost
/// that permission to a denial of its own has no effect, and so has a kick or
/// ban of an Admin its author had seen by anyone but the owner (plan slice
/// S33a, owner decision 30). A denial decodes in the Space scope only; a
/// channel's own access ends through a `CHANNEL_ACCESS_REVOKED` there (plan
/// slice S34c, see [`authorize_channel_access_revoked`]).
fn authorize_denial(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomScopedDenialAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    if validate_scoped_denial_context(operation).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidDenialContext);
    }
    if let Some(membership) = action.grant_operation_id {
        if !state.admitted.contains_key(&membership) {
            return ScopedAuthorization::Pending {
                missing: vec![(body.authority.space_scope, membership)],
            };
        }
        if !is_incarnation_of(state, membership, action.subject_account_id) {
            return ScopedAuthorization::Reject(ScopedRejectReason::DenialMembershipMismatch);
        }
    }
    let (needed, denied) = match action.kind {
        RoomScopedDenialKind::GRANT_REVOKED => (
            RoomPermissions::KICK,
            ScopedRejectReason::KickPermissionDenied,
        ),
        RoomScopedDenialKind::ACCOUNT_BANNED => (
            RoomPermissions::BAN,
            ScopedRejectReason::BanPermissionDenied,
        ),
        // A leave needs no permission bit, only a membership to leave.
        _ => (
            RoomPermissions::NONE,
            ScopedRejectReason::DenialMembershipMismatch,
        ),
    };
    let verdict = require_permission(state, operation, needed, denied);
    if !matches!(
        verdict,
        ScopedAuthorization::Admit | ScopedAuthorization::NoEffect(_)
    ) {
        return verdict;
    }
    let place = ScopedSpacePlace::of(state, operation);
    // Every denial, a leave included, meets the owner it faces (ADR 0063 F6).
    if state.owner_facing(&place, action.subject_account_id) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::OwnerCannotBeDenied);
    }
    let by_owner = state.owned_link(operation).is_ok();
    if verdict != ScopedAuthorization::Admit
        || action.kind == RoomScopedDenialKind::MEMBER_LEFT
        || by_owner
    {
        return verdict;
    }
    if admin_seen_at(state, &place, action.subject_account_id)
        || admin_racing_at(state, &place, action.subject_account_id)
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    verdict
}

/// An unban (ADR 0055 owner decision 28): names 1-128 bans it saw, every
/// one of them an admitted ban of its subject in its own causal past, and
/// needs `unban`. It lifts exactly those bans, so a concurrent ban it never
/// saw stays in force, and it restores no membership: the account joins
/// again only through a new invite (see [`join_standing`]).
fn authorize_observed_unban(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomObservedUnbanAction,
) -> ScopedAuthorization {
    let body = &operation.unsigned.id_body;
    let mut missing = Vec::new();
    for ban_id in action.observed_ban_ids.as_slice() {
        let Some(ban) = state.admitted.get(ban_id) else {
            missing.push((body.authority.space_scope, *ban_id));
            continue;
        };
        let bans_subject = matches!(
            decode_room_scoped_control_action(ban),
            Ok(DecodedRoomScopedControlAction::Denial(denial))
                if denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
                    && denial.subject_account_id == action.subject_account_id
        );
        if !bans_subject {
            return ScopedAuthorization::Reject(ScopedRejectReason::InvalidUnbanContext);
        }
    }
    if !missing.is_empty() {
        return ScopedAuthorization::Pending { missing };
    }
    let past = causal_past(state, operation);
    if action
        .observed_ban_ids
        .as_slice()
        .iter()
        .any(|ban_id| !past.contains(ban_id))
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnbanDoesNotCoverBan);
    }
    require_permission(
        state,
        operation,
        RoomPermissions::UNBAN,
        ScopedRejectReason::UnbanPermissionDenied,
    )
}

/// Defines a role (ADR 0055 plan slice S33a, owner decision 30): needs
/// `manage_roles`, and has no effect when its author does not hold every bit
/// it puts into the role at the definition's own position.
fn authorize_role_defined(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomRoleDefinedAction,
) -> ScopedAuthorization {
    require_grant(state, operation, action.permissions)
}

/// Replaces a role's name and mask (ADR 0055 plan slice S33a, owner
/// decision 30). The role must stand for the update (see
/// [`role_standing`]); it needs `manage_roles`, and has no effect when its
/// author does not hold every bit of the new mask at its position. This
/// applies to a held role too: concurrent revocation of a source providing
/// a new bit takes it from the update. A concurrent deletion leaves an
/// update standing: the role is gone either way.
fn authorize_role_updated(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomRoleUpdatedAction,
) -> ScopedAuthorization {
    let place = ScopedSpacePlace::of(state, operation);
    let role = match role_standing(state, operation, action.role_id, &place) {
        Ok(role) => role,
        Err(verdict) => return verdict,
    };
    // Hostile audit GV-2: the bits an update drops need holding too.
    let held = RoleView::new(state, operation).role_mask(&role);
    require_grant(state, operation, action.permissions.union(held))
}

/// Deletes a role (ADR 0055 plan slice S33a, owner decision 30): the role
/// must stand for the deletion (see [`role_standing`]) -- a concurrent
/// deletion does not change that, so two concurrent ones are both admitted
/// -- and it needs `manage_roles`.
fn authorize_role_deleted(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomRoleDeletedAction,
) -> ScopedAuthorization {
    let place = ScopedSpacePlace::of(state, operation);
    let role = match role_standing(state, operation, action.role_id, &place) {
        Ok(role) => role,
        Err(verdict) => return verdict,
    };
    // Hostile audit GV-2: a deletion needs every bit the role carries.
    let mask = RoleView::new(state, operation).role_mask(&role);
    require_grant(state, operation, mask)
}

/// Assigns a role to one membership incarnation of its subject (ADR 0055
/// plan slice S33a, owner decision 30). The role must stand for the
/// assignment (see [`role_standing`]) and the membership must be one it may
/// name (see [`grant_membership`]). It needs `manage_roles`, and has no
/// effect when its author does not hold every bit of the role's mask at its
/// position; when a deletion of the role, or an unassignment of it from the
/// subject, is concurrent with it, since removal beats a concurrent
/// addition; or when its issuer lacks the class needed to act on the subject.
/// An Owner subject requires the owner; an Admin subject requires the owner
/// or a standing Admin. Self assignment follows the same held-bit rule.
fn authorize_role_assigned(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomRoleAssignedAction,
) -> ScopedAuthorization {
    let place = ScopedSpacePlace::of(state, operation);
    let role = match role_standing(state, operation, action.role_id, &place) {
        Ok(role) => role,
        Err(verdict) => return verdict,
    };
    let subject = action.subject_account_id;
    let membership = action.subject_membership_operation_id;
    if let Err(verdict) = grant_membership(state, operation, subject, membership) {
        return verdict;
    }
    let mask = RoleView::new(state, operation).role_mask(&role);
    let verdict = require_grant(state, operation, mask);
    if verdict != ScopedAuthorization::Admit {
        return verdict;
    }
    let deleted_concurrently = role
        .deletions
        .values()
        .any(|deletion| !deletion.has_seen(&place));
    if deleted_concurrently || removed_concurrently(state, &place, Some(action.role_id), subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::ConcurrentRemoval);
    }
    let by_owner = state.owned_link(operation).is_ok();
    if !by_owner && state.owner_facing(&place, subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    if !by_owner && !author_is_admin(state, operation) && admin_seen_at(state, &place, subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    ScopedAuthorization::Admit
}

/// Unassigns a role (ADR 0055 plan slice S33a, owner decision 30), naming
/// the assignment it had seen: `Pending` until that is admitted, rejected
/// when it is no assignment of this room or the unassignment had not seen
/// it, and without effect when the assignment has none. It needs
/// `manage_roles`, and requires the same Owner/Admin subject hierarchy as
/// assignment. It ends every assignment of that
/// role to that subject it does not causally precede (see
/// [`ScopedRoleRemoval::ends`]).
fn authorize_role_unassigned(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomRoleUnassignedAction,
) -> ScopedAuthorization {
    let assignment_id = action.assignment_operation_id;
    let binds = |assignment: &SignedRoomScopedOperation| {
        validate_role_unassignment_context(assignment, operation).is_ok()
    };
    let place = match removal_standing(state, operation, assignment_id, binds) {
        Ok(place) => place,
        Err(verdict) => return verdict,
    };
    let Some(grant) = state.role_grants.get(&assignment_id) else {
        // An assignment without effect is admitted but never recorded as
        // one, and unassigning it changes nothing.
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    };
    // Hostile audit GV-2: an unassignment needs every bit the role carries.
    let mask = grant
        .role_id
        .and_then(|role_id| state.known_role(role_id))
        .map_or(RoomPermissions::NONE, |role| {
            RoleView::new(state, operation).role_mask(&role)
        });
    let verdict = require_grant(state, operation, mask);
    let by_owner = state.owned_link(operation).is_ok();
    if verdict == ScopedAuthorization::Admit
        && !by_owner
        && (state.owner_facing(&place, grant.account_id)
            || (!author_is_admin(state, operation)
                && admin_seen_at(state, &place, grant.account_id)))
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    verdict
}

/// Appoints an Admin (ADR 0055 plan slice S33a, owner decision 30):
/// owner-only (see [`not_owner`]), naming a membership an appointment may
/// name (see [`grant_membership`]), and without effect when it names the
/// owner, its own author, or when an Admin removal of its subject is
/// concurrent with it.
fn authorize_admin_appointed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomAdminAppointedAction,
) -> ScopedAuthorization {
    if let Err(unowned) = state.owned_link(operation) {
        return not_owner(unowned, ScopedRejectReason::AdminPermissionDenied);
    }
    let subject = action.subject_account_id;
    let membership = action.subject_membership_operation_id;
    if let Err(verdict) = grant_membership(state, operation, subject, membership) {
        return verdict;
    }
    if subject == operation.unsigned.id_body.author_account_id {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::PrivilegedSubject);
    }
    let place = ScopedSpacePlace::of(state, operation);
    if removed_concurrently(state, &place, None, subject) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::ConcurrentRemoval);
    }
    ScopedAuthorization::Admit
}

/// Removes an Admin (ADR 0055 plan slice S33a, owner decision 30):
/// owner-only (see [`not_owner`]), naming the appointment it had seen --
/// `Pending` until that is admitted, rejected when it is no appointment of
/// this room or the removal had not seen it, and without effect when the
/// appointment has none. It
/// ends every appointment of that subject it does not causally precede (see
/// [`ScopedRoleRemoval::ends`]).
fn authorize_admin_removed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    action: &RoomAdminRemovedAction,
) -> ScopedAuthorization {
    if let Err(unowned) = state.owned_link(operation) {
        return not_owner(unowned, ScopedRejectReason::AdminPermissionDenied);
    }
    let appointment_id = action.appointment_operation_id;
    let binds = |appointment: &SignedRoomScopedOperation| {
        validate_admin_removal_context(appointment, operation).is_ok()
    };
    if let Err(verdict) = removal_standing(state, operation, appointment_id, binds) {
        return verdict;
    }
    if !state.role_grants.contains_key(&appointment_id) {
        // An appointment without effect is admitted but never recorded as
        // one, and removing it changes nothing.
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    }
    ScopedAuthorization::Admit
}

/// How the grant `grant_id` an unassignment or Admin removal names stands
/// for it (ADR 0055 plan slice S33a): `Pending` until it is admitted, and
/// rejected when `binds` finds it no grant the removal may name or the
/// removal had not seen it. Returns the removal's own place.
fn removal_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    grant_id: RoomOperationId,
    binds: impl Fn(&SignedRoomScopedOperation) -> bool,
) -> Result<ScopedSpacePlace, ScopedAuthorization> {
    let Some(grant) = state.admitted.get(&grant_id) else {
        let scope = operation.unsigned.id_body.authority.space_scope;
        return Err(ScopedAuthorization::Pending {
            missing: vec![(scope, grant_id)],
        });
    };
    if !binds(grant) {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidRoleContext,
        ));
    }
    let place = ScopedSpacePlace::of(state, operation);
    if !place.has_seen_operation(&grant.unsigned.id_body) {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::RoleReferenceNotCovered,
        ));
    }
    Ok(place)
}

/// How the role `role_id` stands for `operation`, a `ROLE_UPDATED`,
/// `ROLE_DELETED` or `ROLE_ASSIGNED` at `place` naming it (ADR 0055 plan
/// slice S33a, owner decision 30), returning the role as the fold knows it:
/// `Pending` until an operation of that id is admitted; rejected when that
/// is no role definition of this room, when the operation had not seen it,
/// or when it had seen the role's deletion; and without effect when the
/// definition has none.
fn role_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    role_id: RoomOperationId,
    place: &ScopedSpacePlace,
) -> Result<ScopedRoleRecord, ScopedAuthorization> {
    let Some(definition) = state.admitted.get(&role_id) else {
        let scope = operation.unsigned.id_body.authority.space_scope;
        return Err(ScopedAuthorization::Pending {
            missing: vec![(scope, role_id)],
        });
    };
    if validate_role_reference_context(definition, operation).is_err() {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidRoleContext,
        ));
    }
    if !place.has_seen_operation(&definition.unsigned.id_body) {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::RoleReferenceNotCovered,
        ));
    }
    let Some(role) = state.known_role(role_id) else {
        // A definition without effect is admitted but never recorded as a
        // role, and nothing naming it has effect either.
        return Err(ScopedAuthorization::NoEffect(
            ScopedRejectReason::IneffectiveReference,
        ));
    };
    let follows_deletion = role
        .deletions
        .values()
        .any(|deletion| place.has_seen(deletion));
    if follows_deletion {
        return Err(ScopedAuthorization::Reject(ScopedRejectReason::RoleDeleted));
    }
    Ok(role)
}

/// Updates or removes a sound of the Space's pack (soundboard design 2.3):
/// `Pending` until an operation of `sound_id` is admitted; rejected when that
/// is no `SPACE_SOUND_ADDED` the operation had seen; without effect when the
/// add has none. It needs `manage_sounds`, and has no effect when it had seen
/// a removal of the sound, which is terminal. A concurrent removal leaves it
/// standing: the sound is gone either way.
fn authorize_space_sound_changed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    sound_id: RoomOperationId,
) -> ScopedAuthorization {
    let Some(add) = state.admitted.get(&sound_id) else {
        let scope = operation.unsigned.id_body.authority.space_scope;
        return ScopedAuthorization::Pending {
            missing: vec![(scope, sound_id)],
        };
    };
    let place = ScopedSpacePlace::of(state, operation);
    if !matches!(
        decode_room_scoped_control_action(add),
        Ok(DecodedRoomScopedControlAction::SpaceSoundAdded(_))
    ) || !place.has_seen_operation(&add.unsigned.id_body)
    {
        return ScopedAuthorization::Reject(ScopedRejectReason::UnknownSound);
    }
    let Some(sound) = state.sound_records.get(&sound_id) else {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference);
    };
    let verdict = require_permission(
        state,
        operation,
        RoomPermissions::MANAGE_SOUNDS,
        ScopedRejectReason::SoundPermissionDenied,
    );
    if verdict != ScopedAuthorization::Admit {
        return verdict;
    }
    if sound
        .removals
        .values()
        .any(|removal| place.has_seen(removal))
    {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::SoundRemoved);
    }
    ScopedAuthorization::Admit
}

/// [`require_permission`] for `manage_roles`, then that the author holds
/// every bit of `bits` at the operation's own position: an operation that
/// would grant a bit its author lacks there has no effect (ADR 0055 plan
/// slice S33a, owner decision 30).
fn require_grant(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    bits: RoomPermissions,
) -> ScopedAuthorization {
    let standing = governance_standing(state, operation);
    let verdict = standing.verdict(
        RoomPermissions::MANAGE_ROLES,
        ScopedRejectReason::RolePermissionDenied,
    );
    if verdict == ScopedAuthorization::Admit && !standing.holds(bits) {
        return ScopedAuthorization::NoEffect(ScopedRejectReason::RoleGrantExceedsAuthor);
    }
    verdict
}

/// Adds to the denial `denial_id`'s ended incarnations each of `founded`
/// concurrent with it -- neither had seen the other -- so it wins over a
/// concurrent join from then on, as the evaluator's `Ctx::ends` does,
/// without voiding the join (security hunt 2026-11-12, #2): a ban too, so an
/// unban revives no such join (deep audit 2026-11-12, L3). `founded`
/// are the founding operations themselves, since an acceptance being
/// applied is not yet among the admitted ones.
fn end_concurrent_incarnations(
    state: &mut ScopedSpaceState,
    denial_id: RoomOperationId,
    founded: &[&SignedRoomScopedOperation],
) {
    let Some(denial) = state.denials.get(&denial_id) else {
        return;
    };
    let raced: Vec<RoomOperationId> = founded
        .iter()
        .filter(|founding| !denial.ended.contains(&founding.unsigned.operation_id))
        .filter(|founding| {
            !denial.place.has_seen_operation(&founding.unsigned.id_body)
                && !ScopedSpacePlace::of(state, founding).has_seen(&denial.place)
        })
        .map(|founding| founding.unsigned.operation_id)
        .collect();
    if let Some(denial) = state.denials.get_mut(&denial_id) {
        denial.ended.extend(raced);
    }
}

/// The membership incarnations a denial ends besides the one a kick or leave
/// names (see [`ScopedSpaceDenial::ended`]): every effective incarnation of
/// `subject` founded in the denial's causal past that no denial in that past
/// already ended, so no second incarnation outlives a kick (deep audit
/// 2026-11-12, H1). A concurrent kick of one of them therefore intersects
/// with the denial, while a kick its author had seen stays that
/// incarnation's only cut.
fn held_incarnations(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    subject: AccountId,
) -> BTreeSet<RoomOperationId> {
    let past = causal_past(state, operation);
    let already_ended: BTreeSet<RoomOperationId> = state
        .denials
        .iter()
        .filter(|(denial_id, denial)| {
            denial.subject_account_id == subject && past.contains(*denial_id)
        })
        .flat_map(|(_, denial)| denial.ended.iter().copied())
        .collect();
    state
        .incarnations
        .iter()
        .filter(|(founding, account)| {
            **account == subject && past.contains(*founding) && !already_ended.contains(*founding)
        })
        .map(|(founding, _)| *founding)
        .collect()
}

/// Common writer-lane context for every content operation (ADR 0055 plan
/// slice S34b, owner decision 31): resolves the exact (channel, account,
/// membership incarnation) triple the operation's `WRITER_LANE` scope
/// claims, distinguishing genuinely missing evidence (an incarnation never
/// seen anywhere in this reduction, reported in the Space scope it belongs
/// to) from evidence that is present but contradicts the claim (an admitted
/// operation that founds no incarnation of the lane's own author). An
/// incarnation without effect still resolves here; [`lane_standing`] then
/// leaves the lane's content without effect too.
fn writer_lane_context(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(RoomChannelId, AccountId, RoomOperationId), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let scope = body.scope;
    let (Some(channel_id), Some(account_id), Some(membership)) = (
        scope.channel_id,
        scope.subject_account_id,
        scope.authority_grant_id,
    ) else {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::InvalidWriterLaneScope,
        ));
    };
    if !state.admitted.contains_key(&membership) {
        return Err(ScopedAuthorization::Pending {
            missing: vec![(body.authority.space_scope, membership)],
        });
    }
    if !is_incarnation_of(state, membership, account_id) {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::WriterMembershipMismatch,
        ));
    }
    Ok((channel_id, account_id, membership))
}

/// How a content operation stands in its own lane at its own position (ADR
/// 0055 owner decisions 28, 31, 32 and 33): the content judge's
/// [`judge::lane_permission_at`] in the `Kept` reading, the fold's own,
/// returning its author's standing there.
fn lane_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
) -> Result<Standing, ScopedAuthorization> {
    let chain = LaneChainId::in_lane(operation, channel_id, membership);
    let anchors = chain_anchors(state, &chain, Some(operation));
    lane_permission_at(
        state,
        &anchors,
        &chain.at(operation.unsigned.id_body.author_seq),
    )
}

/// `chain`'s anchors as the content index reads them (P-SPACE-AUTHZ): its
/// `OPENED` and `ANCHORED` operations naming one -- for a `judged`
/// operation, those on its own predecessor path, itself included, since an
/// anchor-bearing operation is written under its own anchor and what an
/// operation rests on is admitted before it, whatever order the fold takes
/// the chain's other branches in; else every admitted one -- each anchor
/// holding a loss reaching the lane when the loss is one of its heads or
/// lies in a head's causal past.
fn chain_anchors(
    state: &ScopedSpaceState,
    chain: &LaneChainId,
    judged: Option<&SignedRoomScopedOperation>,
) -> ChainAnchors {
    let operations: Vec<&SignedRoomScopedOperation> = match judged {
        Some(judged) => std::iter::successors(Some(judged), |operation| {
            let previous = operation.unsigned.id_body.previous_operation_id?;
            state.admitted.get(&previous).map(Arc::as_ref)
        })
        .collect(),
        None => state.admitted.values().map(Arc::as_ref).collect(),
    };
    let chain_operations: Vec<(u64, u64)> = operations
        .iter()
        .filter_map(|operation| {
            (LaneChainId::of(operation) == Some(*chain)).then_some((
                operation.unsigned.id_body.author_seq,
                operation.unsigned.id_body.created_at_ms,
            ))
        })
        .collect();
    let mut anchored: Vec<(u64, Vec<RoomOperationId>)> = operations
        .into_iter()
        .filter_map(|operation| {
            if LaneChainId::of(operation) != Some(*chain) {
                return None;
            }
            let anchor = match decode_room_scoped_writer_anchored(operation) {
                Ok(action) => action.anchor,
                Err(_) => {
                    decode_room_scoped_writer_opened(operation)
                        .ok()?
                        .ext
                        .anchor?
                }
            };
            let mut heads = anchor.space.into_inner();
            heads.extend(anchor.channel.into_inner());
            Some((operation.unsigned.id_body.author_seq, heads))
        })
        .collect();
    anchored.sort_by_key(|(author_seq, _)| *author_seq);
    let mut anchors = ChainAnchors {
        anchored_from: anchored.first().map(|(author_seq, _)| *author_seq),
        holds_from: BTreeMap::new(),
        signed_after: BTreeMap::new(),
    };
    // ADR 0066: for each latest-state time, the lowest position on the
    // chain signed after it -- the judged operation's own path, itself
    // included, as the content index reads every stored position.
    for threshold in lane_time_thresholds(state, chain) {
        if let Some(author_seq) = chain_operations
            .iter()
            .filter(|(_, created_at_ms)| *created_at_ms > threshold)
            .map(|(author_seq, _)| *author_seq)
            .min()
        {
            anchors.signed_after.insert(threshold, author_seq);
        }
    }
    for loss_id in lane_losses(state, chain) {
        let first = anchored.iter().find(|(_, heads)| {
            heads.iter().any(|head| {
                *head == loss_id
                    || state
                        .admitted
                        .get(head)
                        .is_some_and(|head| causal_past(state, head).contains(&loss_id))
            })
        });
        if let Some((author_seq, _)) = first {
            anchors.holds_from.insert(loss_id, *author_seq);
        }
    }
    anchors
}

/// The checks every content operation starts with: its writer lane context,
/// its direct dependencies, then how its author stands in its lane (see
/// [`lane_standing`]), which it returns.
fn content_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<Standing, ScopedAuthorization> {
    let (channel_id, _, membership) = writer_lane_context(state, operation)?;
    validate_direct_dependencies(state, operation)?;
    lane_standing(state, operation, channel_id, membership)
}

/// Refuses content in a voice channel (plan milestone M12): a voice channel
/// carries no messages, edits, attachments, reactions or tombstones yet. Its type never
/// changes and content is judged against final governance (see "Two phases"
/// in the module documentation), so the refusal is permanent. Content naming
/// a channel this state does not hold yet goes on to its usual checks.
fn refuse_voice_content(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return Ok(());
    };
    if state.channel_type(channel_id) == Some(RoomChannelType::VOICE) {
        return Err(ScopedAuthorization::Reject(
            ScopedRejectReason::VoiceChannelContent,
        ));
    }
    Ok(())
}

/// [`content_standing`] for a channel object publication, then the epoch it
/// binds (ADR 0055 plan slice S32): an admitted epoch of the publication's
/// own channel, current or not, as [`channel_key_epoch_standing`] decides --
/// `Pending` until an announcement of it is admitted, rejected when it is
/// another channel's -- and last `send_message` and read-write access to the
/// channel at its lane position (ADR 0055 plan slices S34a and S34c): each
/// rejected for an author that never held it there, without effect for one
/// a loss took it from, waiting while a record that may keep it has not
/// arrived (see [`both`]); a missing `send_message` is reported before
/// read-only access. Lane standing comes first, so what a denial left
/// without effect has none whatever it binds. Before all of it, a
/// publication in a voice channel is refused ([`refuse_voice_content`]).
fn publication_standing(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    publication: &ChannelObjectPublication,
) -> Result<(), ScopedAuthorization> {
    refuse_voice_content(state, operation)?;
    let (channel_id, _, membership) = writer_lane_context(state, operation)?;
    validate_direct_dependencies(state, operation)?;
    let standing = lane_standing(state, operation, channel_id, membership)?;
    channel_key_epoch_standing(state, channel_id, publication.epoch_id)?;
    if state
        .channel(channel_id)
        .is_some_and(|channel| channel.expressions)
    {
        return match standing.verdict(
            RoomPermissions::MANAGE_EXPRESSIONS,
            ScopedRejectReason::ExpressionsPermissionDenied,
        ) {
            ScopedAuthorization::Admit => Ok(()),
            ScopedAuthorization::Pending { .. } => Err(ScopedAuthorization::Pending {
                missing: Vec::new(),
            }),
            ScopedAuthorization::NoEffect(_) | ScopedAuthorization::Reject(_) => Err(
                ScopedAuthorization::NoEffect(ScopedRejectReason::ExpressionsPermissionDenied),
            ),
        };
    }
    let sends = standing.verdict(
        RoomPermissions::SEND_MESSAGE,
        ScopedRejectReason::SendMessagePermissionDenied,
    );
    let writes = standing
        .access
        .verdict(AccessLevel::Write, ScopedRejectReason::ChannelReadOnly);
    let attachments = if publication.kind == ChannelPublicationKind::ATTACHMENT {
        standing.verdict(
            RoomPermissions::ATTACH_FILES,
            ScopedRejectReason::AttachPermissionDenied,
        )
    } else {
        ScopedAuthorization::Admit
    };
    match both(both(sends, attachments), writes) {
        ScopedAuthorization::Admit => Ok(()),
        verdict => Err(verdict),
    }
}

/// Direct-dependency resolution for one writer-lane operation, generalising
/// the same structural rule `scoped_support_dependency::validate_scoped_support_dependency`
/// checks against a signature-verified operation pair: same-lane
/// (account/device/device-generation) predecessors must be the exact next
/// sequence, same-lane causal parents must be strictly earlier, cross-lane
/// causal parents may be any order, and every dependency must resolve inside
/// this operation's own scope. This reducer takes already
/// signature-verified input, so it resolves dependencies against
/// [`ScopedSpaceState::admitted`] directly rather than through that helper's
/// `VerifiedScopedSupportSignature` wrapper.
fn validate_direct_dependencies(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedAuthorization> {
    let body = &operation.unsigned.id_body;
    let mut candidates = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        candidates.push(previous);
    }
    candidates.sort_unstable();
    candidates.dedup();

    let mut missing = Vec::new();
    for candidate_id in candidates {
        let Some(parent) = state.admitted.get(&candidate_id) else {
            missing.push((body.scope, candidate_id));
            continue;
        };
        let parent_body = &parent.unsigned.id_body;
        if parent_body.scope != body.scope {
            return Err(ScopedAuthorization::Reject(
                ScopedRejectReason::CrossScopeDependency,
            ));
        }
        let is_previous = body.previous_operation_id == Some(candidate_id);
        let same_lane = parent_body.author_account_id == body.author_account_id
            && parent_body.author_device_id == body.author_device_id
            && parent_body.author_device_generation == body.author_device_generation;
        if is_previous {
            if !same_lane || parent_body.author_seq.checked_add(1) != Some(body.author_seq) {
                return Err(ScopedAuthorization::Reject(
                    ScopedRejectReason::InvalidWriterLanePredecessor,
                ));
            }
        } else if same_lane && parent_body.author_seq >= body.author_seq {
            return Err(ScopedAuthorization::Reject(
                ScopedRejectReason::InvalidWriterLanePredecessor,
            ));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ScopedAuthorization::Pending { missing })
    }
}

/// Admits a `WRITER_LANE_CONTROL` `OPENED`: the device's own writer lane
/// context, direct dependencies and lane standing, exactly as
/// [`authorize_message_created`] checks them for a create, and nothing more.
/// An `OPENED` for a device lane that is already open is admitted as an
/// idempotent no-op (ADR 0055 plan slice S28b) -- its apply is a set insert
/// -- never rejected: rejecting it would make whichever of two concurrent
/// opens folds first the admitted one, so what is admitted, and everything
/// chained after the other open, would depend on fold order. A
/// `KEYS_SEALED` (P-KEY-BUNDLE D4) is judged by [`authorize_keys_sealed`].
/// The retired `KEYS_SEALED` reads as no writer action at all, so it is
/// refused like any other that does not decode.
fn authorize_writer_lane_control(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    // P-FORWARD-COMPAT: an action kind a newer build added is kept at its lane position, as
    // the content index keeps it.
    let action_kind = match room_scoped_writer_action_kind(operation) {
        Ok(kind) => Some(kind),
        Err(RoomScopedWriterShapeError::Unknown(_)) => {
            return authorize_unknown_content(state, operation);
        }
        Err(_) => None,
    };
    if action_kind == Some(RoomScopedWriterActionKind::KEYS_SEALED) {
        return authorize_keys_sealed(state, operation);
    }
    // P-SPACE-AUTHZ: an `ANCHORED` needs lane standing alone, as an `OPENED`
    // does; what it anchors is read by the lane judgments after it.
    let decoded = if action_kind == Some(RoomScopedWriterActionKind::ANCHORED) {
        decode_room_scoped_writer_anchored(operation).map(|_| ())
    } else {
        // ROLLED/REPAIRED transitions decode to a different, larger payload shape
        // than OPENED; rollover/repair is deferred (M04), so anything this OPENED
        // decoder rejects is out of this slice's scope, not a panic.
        decode_room_scoped_writer_opened(operation).map(|_| ())
    };
    match decoded {
        Ok(()) => {}
        Err(RoomScopedWriterShapeError::Unknown(_)) => {
            return authorize_unknown_content(state, operation);
        }
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
    match content_standing(state, operation) {
        Ok(_) => ScopedAuthorization::Admit,
        Err(verdict) => verdict,
    }
}

/// Admits a writer-lane `KEYS_SEALED` (P-KEY-BUNDLE D4): compact sealed
/// keys of one epoch of the lane's channel, sealed by the operation's own
/// author ([`decode_room_scoped_writer_keys_sealed`]), judged as content
/// -- the lane's context, direct dependencies and standing, the epoch as a
/// publication's ([`channel_key_epoch_standing`]), and read access at the
/// sealer's lane position: any reader may hand a key on, and a key that
/// reached a device without access is what the next rotation fixes. No
/// recipient holds the whole operation back: which grant counts for a device
/// is the reading device's to decide.
fn authorize_keys_sealed(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let (epoch_id, root_id) = match decode_room_scoped_writer_keys_sealed(operation) {
        Ok(action) => (action.epoch_id, action.ext.audience_root),
        Err(RoomScopedWriterShapeError::Unknown(_)) => {
            return authorize_unknown_content(state, operation);
        }
        Err(_) => {
            return ScopedAuthorization::Reject(
                ScopedRejectReason::InvalidChannelKeyEpochSealedContext,
            );
        }
    };
    let standing = match content_standing(state, operation) {
        Ok(standing) => standing,
        Err(verdict) => return verdict,
    };
    let Some(channel_id) = operation.unsigned.id_body.scope.channel_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    let line = if let Some(root_id) = root_id {
        let line = hub_core::room_scoped_control::derive_space_key_line_id(state.room_id);
        if !state
            .channel_key_epochs
            .get(&epoch_id)
            .is_some_and(|epoch| {
                epoch.epoch_id_body.channel_id == line
                    && epoch
                        .audience
                        .is_some_and(|binding| binding.root_id == root_id)
            })
        {
            return ScopedAuthorization::Pending {
                missing: Vec::new(),
            };
        }
        line
    } else {
        channel_id
    };
    if let Err(verdict) = channel_key_epoch_standing(state, line, epoch_id) {
        return verdict;
    }
    standing
        .access
        .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied)
}

fn authorize_message(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let publication = match decode_scoped_channel_publication(operation) {
        Ok(publication) => publication,
        // A publication or object kind, or a critical field, a newer build added: kept.
        Err(ChannelPublicationError::Canonical(CanonicalWireError::Unknown(_))) => {
            return authorize_unknown_content(state, operation);
        }
        // A known kind that does not decode is malformed.
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    match publication.kind {
        ChannelPublicationKind::MESSAGE_CREATED => {
            authorize_message_created(state, operation, &publication)
        }
        ChannelPublicationKind::MESSAGE_EDITED => {
            authorize_message_edited(state, operation, &publication)
        }
        // Attachments ride this same MESSAGE operation kind as a distinct
        // publication kind (ADR 0055 plan slice S23, owner decision 21): see
        // `authorize_attachment`.
        ChannelPublicationKind::ATTACHMENT => authorize_attachment(state, operation, &publication),
        // A mini app update (webxdc, note 33) is judged exactly as a new
        // message: `send_message` and write access at its lane position, and
        // its bound epoch. Which instance it names (`original_create_operation_id`)
        // is the reading host's to resolve, never this reducer's: the update
        // decrypts to nothing here, and an instance not stored yet must not
        // hold the author's lane back.
        ChannelPublicationKind::APP_UPDATE => {
            authorize_message_created(state, operation, &publication)
        }
        // `decode_scoped_channel_publication` already rejects a METADATA
        // publication carried by a MESSAGE-kind envelope -- the only way
        // this function is ever reached -- so every publication kind this
        // match can actually see on honest input is covered above. This arm
        // exists only because `ChannelPublicationKind` is a bounded newtype
        // over `u16`, not a real exhaustive enum the compiler can check
        // without one.
        _ => ScopedAuthorization::Reject(ScopedRejectReason::Unsupported),
    }
}

/// Admits a `MESSAGE_CREATED`: its writer lane context, direct dependencies,
/// lane standing, bound epoch and `send_message` (see
/// [`publication_standing`]). A message its author wrote after a denial's
/// cutoff for its lane, or after a loss of `send_message` in the channel, is
/// admitted without effect.
fn authorize_message_created(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    publication: &ChannelObjectPublication,
) -> ScopedAuthorization {
    match publication_standing(state, operation, publication) {
        Ok(_) => ScopedAuthorization::Admit,
        Err(verdict) => verdict,
    }
}

/// Admits an `ATTACHMENT` publication (ADR 0055 plan slice S23, owner
/// decision 21): an attachment's own immutable channel-object publication in
/// its creator's writer scope. Exactly [`authorize_message_created`]'s own
/// checks -- the same [`publication_standing`] a `MESSAGE_CREATED` passes,
/// bound epoch included -- and nothing more, because
/// `decode_scoped_channel_publication` (already run by the
/// caller, `authorize_message`) and `ChannelObjectPublication::validate_shape`
/// (via `ChannelObjectIdentity::validate_shape`'s `ATTACHMENT` branch) have
/// already forced this operation into the author's own `WRITER_LANE` scope
/// with no message identity before this function ever runs. There is no
/// edit/create-pair context to resolve here the way
/// [`authorize_message_edited`] resolves one: an attachment is immutable, one
/// publication is its entire history.
///
/// **What this deliberately does not do, and why.** An attachment
/// *reference* -- which message points at this origin, under what file name,
/// media type and size -- lives inside that message's own encrypted payload
/// (`hub_core::channel_message_payload::ChannelMessageAttachmentReference`),
/// and this reducer decrypts nothing; it only ever sees signed operations and
/// the plaintext canonical bodies carried directly on them. So this function,
/// and [`ScopedSpaceState::attachment_origin`] which records its result, only
/// ever decide "is this operation an admitted `ATTACHMENT` publication, and
/// in which channel and writer scope". They do not and cannot decide whether
/// some message's reference actually binds this origin in the same channel,
/// whether a tombstone on that message disables the reference, or whether
/// this attachment is still referenced by any live message at all -- those
/// are all resolved later, by the layer that decrypts message payloads (a
/// later ADR 0055 plan slice S23 part, in `hub-app`). Nothing here, or
/// anywhere else in this reducer, adds a field to any signed carrier that
/// would expose a reference (its file name, media type or size) in
/// plaintext: that would leak those facts outside the message key, which
/// owner decision 21 forbids. Deleting an attachment origin itself is
/// likewise out of scope here -- a tombstone only ever targets a
/// `MESSAGE_CREATED` (see [`authorize_moderation`] and
/// `hub_core::channel_tombstone`) -- so a message's references, not the
/// origin publication, are what the decrypting read side disables.
fn authorize_attachment(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    publication: &ChannelObjectPublication,
) -> ScopedAuthorization {
    match publication_standing(state, operation, publication) {
        Ok(_) => ScopedAuthorization::Admit,
        Err(verdict) => verdict,
    }
}

/// Admits a `MESSAGE_EDITED` publication (ADR 0055 plan slice S21): a
/// revision of an already-admitted `MESSAGE_CREATED` in the same message
/// identity. The fresh object nonce a revision carries already gives it an
/// independent content key (see `derive_channel_message_key` in
/// `hub-crypto`), so this function's whole job is admission, not crypto.
///
/// Checks run in this order, each for its own reason:
///
/// 1. **The editor's own writer lane, direct dependencies, lane standing,
///    bound epoch and `send_message`** ([`publication_standing`]), exactly
///    as [`authorize_message_created`] checks them for a create:
///    structurally an edit is just another operation in its author's own
///    `WRITER_LANE` chain, and needs the same evidence a create does before
///    anything about *which* message it edits is even considered. An edit
///    after a denial's cutoff for its lane has no effect, whatever it edits.
///    Its epoch need not be its create's: an edit is encrypted under
///    whatever epoch is current when it is written (plan slice S32).
/// 2. **The referenced create is admitted.** `original_create_operation_id`
///    is a [`RoomOperationId`] reference, the same shape of evidence
///    `authorize_target_invite_accepted`'s `invite_operation_id` and
///    `authorize_channel_access_granted`'s member `membership_operation_id`
///    already resolve against [`ScopedSpaceState::admitted`]: absent means
///    "not in this reduction yet", not "wrong", so this is `Pending` naming
///    the exact id, never a hard `Reject`. Owner decision 17 (ADR 0055,
///    "scoped dependencies") only *forces* `Pending` for a same-scope
///    structural reference (`previous_operation_id`/same-scope
///    `causal_parents`); it does not reach a cross-carrier semantic
///    reference like this one, the same distinction
///    `authorize_channel_placement_set`'s doc comment draws for a
///    placement's `category_id`. But unlike that `category_id`, this
///    reference names an operation, and step 4 below cannot be decided
///    without it (the create is what tells us who the message's author is).
///    So this reducer extends decision 17's non-punitive-on-reordering
///    treatment to this reference too, on the same reasoning the two
///    governance examples above already establish: missing evidence that
///    may simply not have arrived yet must not turn a valid edit into a
///    permanent rejection. It cannot stall forever, because the create is
///    admitted or rejected entirely on its own terms the moment it arrives,
///    and `reduce_scoped_space`'s fixed-point loop then retries this edit
///    automatically.
///
///    This particular reference happens to be same-scope in practice (an
///    edit and its create both end up in the editor's own `WRITER_LANE`,
///    since step 4 forces editor == author) -- but that is a consequence of
///    this action's own rule, not of decision 17 reaching further than the
///    governance cases above. Contrast [`authorize_moderation`], whose
///    equivalent reference is routinely cross-scope.
/// 3. **[`validate_channel_message_edit_context`] accepts the pair**: kind
///    checks, the exact create-operation-id binding, matching message
///    identity, a genuinely different content id. A pair that fails this is
///    definite, known-bad evidence, not something a later arrival could
///    fix, so `Reject`, never `Pending`.
/// 4. **The editor is the original author.** `hub-core`'s own identity shape
///    rules (`ChannelObjectIdentity::validate_shape`'s
///    `message.author_account_id == self.author_account_id` rule, combined
///    with `decode_scoped_channel_publication`'s envelope/identity
///    cross-check) already make it impossible to construct a *shape-valid*
///    edit whose message identity resolves to someone else's create and
///    still pass step 3 -- so on honest wire data this can never actually
///    fire. It stays an explicit, direct comparison of the two operations'
///    own `author_account_id` anyway, the same belt-and-suspenders choice
///    [`writer_lane_context`] already makes for the grant it resolves:
///    "nobody edits someone else's message, whatever their permissions" is a
///    rule this reducer states plainly, not one a reader has to re-derive
///    from a chain of shape invariants in a different crate.
///
/// Deliberately **not** checked: whether the message is already deleted
/// (ADR 0055 plan slice S28b). An edit of a deleted message is admitted like
/// any other: rejecting it would make admission depend on whether the
/// tombstone happened to fold first, and [`extend_scoped_space`] relies on
/// no message-kind admission ever depending on fold order. Delete still
/// beats edit, on read -- [`ScopedSpaceState::is_message_deleted`] wins over
/// [`ScopedSpaceState::message_edit`] whatever the latter reports (see
/// [`ScopedSpaceState`]'s `deleted_messages` field doc comment). Refusing to
/// *author* such an edit is a caller's own rule, not an admission rule.
fn authorize_message_edited(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    publication: &ChannelObjectPublication,
) -> ScopedAuthorization {
    if let Err(verdict) = publication_standing(state, operation, publication) {
        return verdict;
    }
    let body = &operation.unsigned.id_body;
    // `ChannelObjectPublication::validate_shape`, already run by the
    // caller's `decode_scoped_channel_publication`, forces this to `Some`
    // whenever `publication.kind` is `MESSAGE_EDITED`.
    let Some(create_operation_id) = publication.original_create_operation_id else {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload);
    };
    let Some(original) = state.admitted.get(&create_operation_id) else {
        let scope = body.authority.channel_scope.unwrap_or(body.scope);
        return ScopedAuthorization::Pending {
            missing: vec![(scope, create_operation_id)],
        };
    };
    if validate_channel_message_edit_context(operation, original).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidMessageEditContext);
    }
    if original.unsigned.id_body.author_account_id != body.author_account_id {
        return ScopedAuthorization::Reject(ScopedRejectReason::MessageEditAuthorMismatch);
    }
    ScopedAuthorization::Admit
}

/// Admits a `MODERATION` operation carrying a channel message tombstone
/// (ADR 0055 plan slice S21): deletes an already-admitted message, possibly
/// on behalf of an actor other than its author.
///
/// Checks mirror [`authorize_message_edited`], with the differences that
/// function's own doc comment predicts:
///
/// 1. **The actor's own writer lane, direct dependencies and lane
///    standing** (see [`content_standing`]): a tombstone its actor wrote
///    after a denial's cutoff for the actor's lane has no effect.
///    `decode_scoped_channel_tombstone` already requires this operation's
///    own scope to be a `WRITER_LANE` (and, via
///    `RoomScopedOperationIdBody::validate_shape`, that lane's subject is
///    the actor) and same-channel with the message it targets -- see that
///    function's own doc comment for exactly what it enforces, which this
///    function does not repeat. It is the *actor's* lane, not the message
///    author's, whenever they differ, so a moderator deletes through their
///    own chain, never the victim's.
/// 2. **The target create is admitted**, else `Pending` naming it -- same
///    reasoning as [`authorize_message_edited`] step 2: a
///    [`RoomOperationId`] reference this reducer cannot decide the
///    operation without (here, to learn the message's author for step 4),
///    so absence is missing evidence, not contradicted evidence. Unlike an
///    edit's reference to its own create, this one is routinely
///    **cross-scope**: the tombstone lives in the actor's own
///    `WRITER_LANE`, but the create it names lives in the *original
///    author's* `WRITER_LANE` -- a different scope whenever the actor is
///    not the author. Decision 17 does not distinguish same- from
///    cross-scope operation-id references -- it simply does not reach a
///    semantic reference like this one either way (see
///    [`authorize_message_edited`] step 2) -- so this reducer applies the
///    identical "missing evidence, not contradicted evidence" reasoning
///    regardless of which side of that split a given tombstone lands on.
///    The scope named in the `Pending` tuple is the best this reducer can
///    state without the very evidence it is waiting for: the channel
///    authority scope every `WRITER_LANE` operation's own authority already
///    proves (`body.authority.channel_scope`, guaranteed `Some` for a
///    `WRITER_LANE` operation by `RoomScopedOperationAuthority::validate_shape`),
///    not the exact writer lane the create turns out to live in -- this
///    reducer cannot name that lane yet because it does not yet know the
///    author, which is exactly the fact it is waiting on the create to
///    supply. This cannot stall forever: the create is admitted or rejected
///    entirely on its own terms the moment it arrives, independent of this
///    tombstone, and `reduce_scoped_space`'s fixed-point loop retries this
///    operation automatically once it has.
/// 3. **[`validate_channel_tombstone_context`] accepts the pair**: the
///    create really is a `MESSAGE_CREATED`, the tombstone's claimed
///    operation id really is the create's, and the create's message
///    identity really is the one the tombstone names. Known-bad evidence,
///    so `Reject`, never `Pending`.
/// 4. **The actor holds deletion authority**: either they are the message's
///    own author (deleting your own message needs no extra bit, the same
///    way every self-service action in this reducer works), or they held
///    [`RoomPermissions::DELETE_OTHERS_MESSAGES`] at the tombstone's own lane
///    position (ADR 0055 plan slice S34a; see [`lane_standing`]) -- from the
///    default member mask, a role or the Admin class of their lane's
///    incarnation, where no loss recorded in this channel took it. A
///    tombstone whose actor lost the bit to such a loss has no effect, and
///    one that holds it only if a loss's record not arrived yet keeps it
///    waits.
///
/// A tombstone of a message that itself has no effect is still admitted:
/// the message was admitted as causal evidence, and a moderator may have
/// deleted it before learning that its author's permission was gone.
///
/// Deliberately **not** checked: whether the message is already deleted
/// (ADR 0055 plan slice S28b). A second tombstone for the same create is
/// admitted as an idempotent no-op -- [`apply_admitted_moderation`] only
/// inserts into a set -- rather than rejected the way a second
/// `CATEGORY_ARCHIVED` is: rejecting it would make which of two concurrent
/// tombstones is admitted, and everything chained after the other one,
/// depend on fold order, which [`extend_scoped_space`] relies on never
/// happening for a message-kind operation.
fn authorize_moderation(
    state: &ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> ScopedAuthorization {
    let tombstone = match decode_scoped_channel_tombstone(operation) {
        Ok(tombstone) => tombstone,
        Err(ChannelTombstoneError::Canonical(CanonicalWireError::Unknown(_))) => {
            return authorize_unknown_content(state, operation);
        }
        Err(_) => return ScopedAuthorization::Reject(ScopedRejectReason::InvalidPayload),
    };
    if let Err(verdict) = refuse_voice_content(state, operation) {
        return verdict;
    }
    let standing = match content_standing(state, operation) {
        Ok(standing) => standing,
        Err(verdict) => return verdict,
    };
    let body = &operation.unsigned.id_body;
    let create_operation_id = tombstone.original_create_operation_id;
    let Some(original) = state.admitted.get(&create_operation_id) else {
        let scope = body.authority.channel_scope.unwrap_or(body.scope);
        return ScopedAuthorization::Pending {
            missing: vec![(scope, create_operation_id)],
        };
    };
    if validate_channel_tombstone_context(operation, original).is_err() {
        return ScopedAuthorization::Reject(ScopedRejectReason::InvalidMessageTombstoneContext);
    }
    if original.unsigned.id_body.author_account_id == body.author_account_id {
        return ScopedAuthorization::Admit;
    }
    if body
        .scope
        .channel_id
        .and_then(|channel_id| state.channel(channel_id))
        .is_some_and(|channel| channel.expressions)
        && standing.verdict(
            RoomPermissions::DELETE_OTHERS_MESSAGES,
            ScopedRejectReason::MessageDeletePermissionDenied,
        ) != ScopedAuthorization::Admit
    {
        // Review M3: there `manage_expressions` also removes a pack item;
        // `delete_others_messages` keeps its ordinary reach.
        return match standing.verdict(
            RoomPermissions::MANAGE_EXPRESSIONS,
            ScopedRejectReason::ExpressionsPermissionDenied,
        ) {
            ScopedAuthorization::Admit => ScopedAuthorization::Admit,
            ScopedAuthorization::Pending { .. } => ScopedAuthorization::Pending {
                missing: Vec::new(),
            },
            ScopedAuthorization::NoEffect(_) | ScopedAuthorization::Reject(_) => {
                ScopedAuthorization::NoEffect(ScopedRejectReason::ExpressionsPermissionDenied)
            }
        };
    }
    standing.verdict(
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        ScopedRejectReason::MessageDeletePermissionDenied,
    )
}

/// Applies an operation `authorize_scoped_operation` has already admitted.
/// Trusts that admission without re-checking it, and never fails: every
/// value it reads back out has already round-tripped through decoding once
/// during authorization. An `OPENED` for a device lane that is already open
/// is a no-op set insert (see [`authorize_writer_lane_control`]).
fn apply_admitted_operation(
    state: &mut ScopedSpaceState,
    operation: Arc<SignedRoomScopedOperation>,
) {
    let operation_id = operation.unsigned.operation_id;
    let body = &operation.unsigned.id_body;
    match body.operation_kind {
        RoomOperationKind::GOVERNANCE => {
            apply_admitted_governance(state, &operation, operation_id, body);
        }
        RoomOperationKind::WRITER_LANE_CONTROL => {
            if let (Some(channel_id), Some(account_id), Some(membership)) = (
                body.scope.channel_id,
                body.scope.subject_account_id,
                body.scope.authority_grant_id,
            ) {
                state
                    .writer_lanes
                    .entry((channel_id, account_id, membership))
                    .or_default()
                    .insert((body.author_device_id, body.author_device_generation));
            }
        }
        RoomOperationKind::MESSAGE => apply_admitted_message(state, &operation, operation_id),
        RoomOperationKind::MODERATION => apply_admitted_moderation(state, &operation),
        _ => {}
    }
    state.admitted.insert(operation_id, operation);
}

/// Admits an operation `authorize_scoped_operation` found to have no effect
/// (ADR 0055 owner decision 28): it joins the admitted set, so every
/// operation naming it still resolves, and nothing else changes.
fn apply_ineffective_operation(
    state: &mut ScopedSpaceState,
    operation: Arc<SignedRoomScopedOperation>,
    reason: ScopedRejectReason,
) {
    let operation_id = operation.unsigned.operation_id;
    if lost_to_a_loss(reason)
        && let Ok(DecodedRoomScopedControlAction::TargetInviteCreated(action)) =
            decode_room_scoped_control_action(&operation)
    {
        state.lost_invites.insert(
            operation_id,
            scoped_space_invite(&operation.unsigned.id_body, &action),
        );
    }
    state.ineffective.insert(operation_id, reason);
    state.admitted.insert(operation_id, operation);
}

/// The invite record of `body`'s `action`, neither accepted nor cancelled.
fn scoped_space_invite(
    body: &RoomScopedOperationIdBody,
    action: &hub_core::room_scoped_control::RoomTargetInviteAction,
) -> ScopedSpaceInvite {
    ScopedSpaceInvite {
        issuer_account_id: body.author_account_id,
        issuer_device_id: body.author_device_id,
        target_account_id: action.target_account_id,
        issued_at_ms: body.created_at_ms,
        expires_at_ms: action.expires_at_ms,
        accepted_by: None,
        cancelled: false,
    }
}

/// Whether `reason` is a loss of its author's standing: the effect a later
/// record judged at its own position may still find standing (see
/// `lost_invites`), as the evaluator's `Ctx::acceptance_alone` reads it.
fn lost_to_a_loss(reason: ScopedRejectReason) -> bool {
    matches!(
        reason,
        ScopedRejectReason::AfterDenialCutoff | ScopedRejectReason::PermissionRevoked
    )
}

/// `MESSAGE_CREATED` needs no bookkeeping beyond `admitted` itself (its own
/// `apply_admitted_operation` insert, right after this call returns).
/// `MESSAGE_EDITED` records its create's winning edit: the greater of the
/// current winner's and this edit's `(created_at_ms, operation_id)`, the G9
/// order (ADR 0055 plan slice S28b). Comparing keys, rather than letting the
/// last edit applied overwrite the rest the way `CategoryUpdated`'s fields
/// do, makes the winner the same whatever order the edits fold in -- across
/// [`extend_scoped_space`] calls as much as within one canonical order.
/// `ATTACHMENT` (ADR 0055 plan slice S23, owner decision 21) records its own
/// origin: a plain first-write, since `authorize_attachment` already
/// required a fresh `WRITER_LANE` operation id, which cannot collide with
/// one already admitted.
fn apply_admitted_message(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    operation_id: RoomOperationId,
) {
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return;
    };
    let body = &operation.unsigned.id_body;
    match publication.kind {
        ChannelPublicationKind::MESSAGE_EDITED => {
            if let Some(create_operation_id) = publication.original_create_operation_id {
                let key = (body.created_at_ms, operation_id);
                let winner = state
                    .message_edits
                    .entry(create_operation_id)
                    .or_insert(key);
                if key > *winner {
                    *winner = key;
                }
            }
        }
        ChannelPublicationKind::ATTACHMENT => {
            if let (Some(channel_id), Some(account_id), Some(membership_operation_id)) = (
                body.scope.channel_id,
                body.scope.subject_account_id,
                body.scope.authority_grant_id,
            ) {
                state.attachment_origins.insert(
                    operation_id,
                    ScopedAttachmentOrigin {
                        channel_id,
                        account_id,
                        membership_operation_id,
                    },
                );
            }
        }
        _ => {}
    }
}

/// Records a tombstone's target as deleted: a set insert, so a second
/// tombstone for the same create (admitted as an idempotent no-op, see
/// [`authorize_moderation`]) changes nothing, and the order two tombstones
/// fold in never matters.
fn apply_admitted_moderation(state: &mut ScopedSpaceState, operation: &SignedRoomScopedOperation) {
    let Ok(tombstone) = decode_scoped_channel_tombstone(operation) else {
        return;
    };
    state
        .deleted_messages
        .insert(tombstone.original_create_operation_id);
}

/// Applies an admitted governance operation with effect, and starts the
/// state's losses index afresh, since whatever this changes can change a
/// loss or a source of permission (see [`LossIndexCache`]).
fn apply_admitted_governance(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    operation_id: RoomOperationId,
    body: &RoomScopedOperationIdBody,
) {
    state.losses = LossIndexCache::default();
    let Ok(decoded) = decode_room_scoped_control_action(operation) else {
        return;
    };
    match decoded {
        DecodedRoomScopedControlAction::LossVoided(void) => {
            state.voids.insert(void.loss_operation_id);
        }
        DecodedRoomScopedControlAction::DevicePastFixed(fix) => {
            let device = (fix.subject_account_id, fix.device_id, fix.device_generation);
            let known = state.device_fixes.get(&device).cloned().unwrap_or_default();
            let past = causal_past(state, operation);
            let author = space_chain(body);
            let past_fixes = known
                .iter()
                .filter(|(other, known)| past.contains(*other) && known.author != author)
                .map(|(other, _)| *other)
                .collect();
            let tops = fix
                .tops
                .as_slice()
                .iter()
                .map(|top| (top.scope_id, top.operation_id))
                .collect();
            state.device_fixes.entry(device).or_default().insert(
                operation_id,
                ScopedDeviceFix {
                    past_fixes,
                    author,
                    tops,
                },
            );
        }
        DecodedRoomScopedControlAction::JoinLinkCreated(link) => {
            state
                .group_links
                .insert(operation_id, (body.author_account_id, link));
        }
        DecodedRoomScopedControlAction::JoinLinkRevoked(revoke) => {
            state
                .group_link_revocations
                .entry(revoke.link_operation_id)
                .or_default()
                .push(operation_id);
        }

        DecodedRoomScopedControlAction::SpaceCreated(action) => {
            state
                .memberships
                .insert(action.genesis.creator_account_id, operation_id);
            state
                .incarnations
                .insert(operation_id, action.genesis.creator_account_id);
            state.genesis = Some(ScopedSpaceGenesis {
                identity: action.genesis,
                founder_account_id: action.genesis.creator_account_id,
                name: action.name,
                default_member_permissions: action.default_member_permissions,
                operation_id,
            });
        }
        DecodedRoomScopedControlAction::ChannelCreated(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                // Review M2: only a text channel holds the pack.
                let expressions = super::marks_expressions_channel(&action);
                state.channels.insert(
                    channel_id,
                    ScopedSpaceChannel {
                        operation_id,
                        name: action.name,
                        topic: None,
                        icon: action.icon,
                        chat: None,
                        cover: None,
                        channel_type: action.channel_type,
                        expressions,
                        archived: None,
                    },
                );
            }
        }
        DecodedRoomScopedControlAction::TargetInviteCreated(action) => {
            state
                .invites
                .insert(operation_id, scoped_space_invite(body, &action));
        }
        DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
            let invite_id = action.invite_operation_id;
            if let Some(invite) = state.invites.get_mut(&invite_id) {
                invite.accepted_by = Some(operation_id);
            }
            if let Some(invite) = state.lost_invites.get_mut(&invite_id) {
                invite.accepted_by = Some(operation_id);
            }
            state
                .memberships
                .insert(action.target_account_id, operation_id);
            state
                .incarnations
                .insert(operation_id, action.target_account_id);
            let denials: Vec<RoomOperationId> = state
                .denials
                .iter()
                .filter(|(_, denial)| denial.subject_account_id == action.target_account_id)
                .map(|(denial_id, _)| *denial_id)
                .collect();
            for denial_id in denials {
                end_concurrent_incarnations(state, denial_id, &[operation]);
            }
            let history = join_history_policy(state, operation);
            state.join_histories.insert(operation_id, history);
        }
        DecodedRoomScopedControlAction::TargetInviteCancelled(action) => {
            if let Some(invite) = state.invites.get_mut(&action.invite_operation_id) {
                invite.cancelled = true;
            }
        }
        DecodedRoomScopedControlAction::ChannelAccessGranted(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.access_grants.insert(
                    operation_id,
                    ScopedAccessGrant {
                        channel_id,
                        grantee: action.grantee,
                        mode: action.mode,
                        history: action.history,
                    },
                );
                let index = match action.grantee {
                    RoomChannelAccessGrantee::Member { account_id, .. } => state
                        .channel_access_grants
                        .entry((channel_id, account_id))
                        .or_default(),
                    RoomChannelAccessGrantee::Role { .. } | RoomChannelAccessGrantee::Everyone => {
                        state.shared_access_grants.entry(channel_id).or_default()
                    }
                };
                index.insert(operation_id);
            }
        }
        // Only an admitted revocation with effect ends its grant, which its
        // authorization found with effect in the same channel (ADR 0055 plan
        // slice S34c).
        DecodedRoomScopedControlAction::ChannelAccessRevoked(action) => {
            let grantee = state
                .access_grants
                .get(&action.grant_operation_id)
                .map(|grant| grant.grantee);
            if let (Some(channel_id), Some(grantee)) = (body.scope.channel_id, grantee) {
                let past = Arc::new(causal_past(state, operation));
                state.access_revocations.insert(
                    operation_id,
                    ScopedAccessRevocation {
                        channel_id,
                        grant_operation_id: action.grant_operation_id,
                        grantee,
                        past,
                    },
                );
            }
        }
        // Every admitted epoch stays (ADR 0055 plan slice S32). The current
        // one is the highest number, then the lowest operation id, as the
        // evaluator's state keeps it: of two concurrent INITIALs or rotations
        // naming the same predecessor, both stay resolvable (review R1).
        DecodedRoomScopedControlAction::ChannelKeyEpoch(action) => {
            if let Ok(epoch_id) = derive_channel_key_epoch_id(&action.epoch) {
                let channel_id = action.epoch.channel_id;
                let supersedes = state.channel_key_epoch(channel_id).is_none_or(|current| {
                    (action.epoch.epoch, std::cmp::Reverse(operation_id))
                        > (current.epoch, std::cmp::Reverse(current.operation_id))
                });
                state.channel_key_epochs.insert(
                    epoch_id,
                    ScopedChannelKeyEpoch {
                        audience: action.ext.audience,
                        audience_root: action.ext.audience_root.clone().map(std::sync::Arc::new),
                        epoch_id,
                        epoch_id_body: action.epoch,
                        epoch: action.epoch.epoch,
                        key_commitment: action.epoch.key_commitment,
                        key_bundle: action.ext.key_bundle,
                        operation_id,
                    },
                );
                if supersedes {
                    state
                        .current_channel_key_epochs
                        .insert(channel_id, epoch_id);
                }
            }
        }
        // `authorize_category_created` already rejected a colliding id, so
        // this insert is a plain first-write; `derive_room_category_id`
        // failing here would mean the payload changed shape between
        // authorization and application, which cannot happen within one
        // `reduce_scoped_space` call (see this function's own doc comment).
        DecodedRoomScopedControlAction::CategoryCreated(action) => {
            if let Ok(category_id) = derive_room_category_id(&action.category) {
                state.categories.insert(
                    category_id,
                    ScopedSpaceCategory {
                        operation_id,
                        name: action.name,
                        order_key: action.order_key,
                        archived: false,
                    },
                );
            }
        }
        // Plain field overwrite, applied in `reduce_scoped_space`'s
        // canonical order: see `ScopedSpaceCategory`'s doc comment for why
        // that alone makes concurrent updates fold deterministically.
        DecodedRoomScopedControlAction::CategoryUpdated(action) => {
            if let Some(category) = state.categories.get_mut(&action.category_id) {
                if let Some(name) = action.name {
                    category.name = name;
                }
                if let Some(order_key) = action.order_key {
                    category.order_key = order_key;
                }
            }
        }
        // Only the `archived` flag; name and order_key are left exactly as
        // last admitted (see `ScopedSpaceCategory`'s doc comment).
        DecodedRoomScopedControlAction::CategoryArchived(action) => {
            if let Some(category) = state.categories.get_mut(&action.category_id) {
                category.archived = true;
            }
        }
        // Plain overwrite, same rule as CategoryUpdated: the channel's
        // scope (not the action) supplies which channel this placement is
        // for, exactly as ChannelAccessGranted/ChannelKeyEpoch read their
        // channel id from `body.scope.channel_id` rather than the action.
        DecodedRoomScopedControlAction::ChannelPlacementSet(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.channel_placements.insert(
                    channel_id,
                    ScopedChannelPlacement {
                        category_id: action.category_id,
                        order_key: action.order_key,
                    },
                );
            }
        }
        // Plain overwrite, same rule as CategoryUpdated/ChannelPlacementSet:
        // a `None` avatar overwrites to "no avatar", an ordinary outcome,
        // not a distinct "clear" operation.
        DecodedRoomScopedControlAction::SpaceAvatarSet(action) => {
            state.space_avatar = action.avatar.map(|avatar| ScopedSpaceAvatarState {
                operation_id,
                avatar,
            });
        }
        // Plain overwrite, same rule as CategoryUpdated/ChannelPlacementSet/
        // SpaceAvatarSet: whichever SPACE_JOIN_POLICY_SET
        // `reduce_scoped_space`'s canonical order applies last wins.
        DecodedRoomScopedControlAction::SpaceJoinPolicySet(action) => {
            state.join_policy = Some(ScopedSpaceJoinPolicyState {
                operation_id,
                policy: action.policy,
            });
        }
        DecodedRoomScopedControlAction::SpaceInfrastructureSet(action) => {
            state.infrastructure = Some((operation_id, action.clone()));
        }
        // The same plain overwrite, kept as the order the fold applied each
        // setting in, since a join reads the last one of those in its own
        // causal past (ADR 0055 plan slice S35, `join_history_policy`).
        DecodedRoomScopedControlAction::SpaceHistoryPolicySet(action) => {
            let applied = state.history_policies.len();
            state
                .history_policies
                .insert(operation_id, (applied, action.history));
        }
        DecodedRoomScopedControlAction::Denial(action) => {
            let mut ended = held_incarnations(state, operation, action.subject_account_id);
            ended.extend(action.grant_operation_id);
            let place = ScopedSpacePlace::of(state, operation);
            state.denials.insert(
                operation_id,
                ScopedSpaceDenial {
                    kind: action.kind,
                    subject_account_id: action.subject_account_id,
                    space_tops: subject_space_tops(state, operation, action.subject_account_id),
                    ended,
                    place,
                },
            );
            let founded: Vec<Arc<SignedRoomScopedOperation>> = state
                .incarnations
                .iter()
                .filter(|(_, account)| **account == action.subject_account_id)
                .filter_map(|(founding, _)| state.admitted.get(founding).cloned())
                .collect();
            let founded: Vec<&SignedRoomScopedOperation> =
                founded.iter().map(|founding| founding.as_ref()).collect();
            end_concurrent_incarnations(state, operation_id, &founded);
        }
        DecodedRoomScopedControlAction::ObservedUnban(action) => {
            for ban_id in action.observed_ban_ids.into_inner() {
                state.unbans.entry(ban_id).or_default().insert(operation_id);
            }
        }
        // A role's id is its definition's operation id, which is also that
        // write's key among the role's writes.
        DecodedRoomScopedControlAction::RoleDefined(action) => {
            let write = ScopedRoleWrite {
                name: action.name,
                permissions: action.permissions,
                color: action.color,
                badge: action.badge,
                hoist: action.hoist,
                created_at_ms: body.created_at_ms,
                place: ScopedSpacePlace::of(state, operation),
                removed: RoomPermissions::NONE,
            };
            state.roles.insert(
                operation_id,
                ScopedRoleRecord {
                    writes: BTreeMap::from([(operation_id, write)]),
                    deletions: BTreeMap::new(),
                },
            );
        }
        // Every write stays: which ones resolve the role depends on how they
        // follow one another, never on the order they fold in. What an update
        // drops of the mask it had seen -- the writes of the role in its own
        // causal past, all admitted before it -- is what it takes from the
        // role's holders (ADR 0055 plan slice S34a).
        DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(action) => {
            let place = ScopedSpacePlace::of(state, operation);
            let seen: BTreeMap<_, _> = state
                .everyone_writes
                .iter()
                .filter(|(_, write)| place.has_seen(&write.place))
                .map(|(id, write)| (*id, write.clone()))
                .collect();
            let genesis = state
                .default_member_permissions()
                .unwrap_or(RoomPermissions::NONE);
            let removed_allow = permission_pair(&seen, genesis)
                .0
                .difference(action.permissions);
            state.everyone_writes.insert(
                operation_id,
                ScopedPermissionWrite {
                    allow: action.permissions,
                    deny: RoomPermissions::NONE,
                    place,
                    removed_allow,
                    added_deny: RoomPermissions::NONE,
                },
            );
        }
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(action) => {
            // An override's versions are channel records: which of them it
            // had seen is measured on the channel's own chains, not the
            // Space's (a Space place would compare unrelated positions).
            let place = ScopedSpacePlace::in_own_scope(state, operation);
            if let Some(channel) = body.scope.channel_id {
                let writes = state
                    .override_writes
                    .entry((channel, action.target))
                    .or_default();
                let seen: BTreeMap<_, _> = writes
                    .iter()
                    .filter(|(_, write)| place.has_seen(&write.place))
                    .map(|(id, write)| (*id, write.clone()))
                    .collect();
                let (old_allow, old_deny) = permission_pair(&seen, RoomPermissions::NONE);
                writes.insert(
                    operation_id,
                    ScopedPermissionWrite {
                        allow: action.allow,
                        deny: action.deny,
                        place,
                        removed_allow: old_allow.difference(action.allow),
                        added_deny: action.deny.difference(old_deny),
                    },
                );
            }
        }
        // ADR 0061: not modelled by the oracle.
        DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_)
        | DecodedRoomScopedControlAction::ChannelPermissionSyncSet(_) => {}
        DecodedRoomScopedControlAction::RoleUpdated(action) => {
            let place = ScopedSpacePlace::of(state, operation);
            if let Some(role) = state.roles.get_mut(&action.role_id) {
                let seen: Vec<(RoomOperationId, &ScopedRoleWrite)> = role
                    .writes
                    .iter()
                    .filter(|(_, write)| place.has_seen(&write.place))
                    .map(|(write_id, write)| (*write_id, write))
                    .collect();
                let removed = frontier_mask(&seen).difference(action.permissions);
                let write = ScopedRoleWrite {
                    name: action.name,
                    permissions: action.permissions,
                    color: action.color,
                    badge: action.badge,
                    hoist: action.hoist,
                    created_at_ms: body.created_at_ms,
                    place,
                    removed,
                };
                role.writes.insert(operation_id, write);
            }
        }
        DecodedRoomScopedControlAction::RoleDeleted(action) => {
            let place = ScopedSpacePlace::of(state, operation);
            if let Some(role) = state.roles.get_mut(&action.role_id) {
                role.deletions.insert(operation_id, place);
            }
        }
        // Soundboard design 2.3: every write and removal stays, so which
        // write names the sound depends on how they follow one another,
        // never on the order they fold in.
        DecodedRoomScopedControlAction::SpaceSoundAdded(action) => {
            let write = ScopedSoundWrite {
                name: action.name,
                emoji: action.emoji,
                created_at_ms: body.created_at_ms,
                place: ScopedSpacePlace::of(state, operation),
            };
            state.sound_records.insert(
                operation_id,
                ScopedSoundRecord {
                    clip: action.clip,
                    uploader: body.author_account_id,
                    created_at_ms: body.created_at_ms,
                    writes: BTreeMap::from([(operation_id, write)]),
                    removals: BTreeMap::new(),
                },
            );
            resolve_space_sound(state, operation_id);
        }
        DecodedRoomScopedControlAction::SpaceSoundUpdated(action) => {
            let write = ScopedSoundWrite {
                name: action.name,
                emoji: action.emoji,
                created_at_ms: body.created_at_ms,
                place: ScopedSpacePlace::of(state, operation),
            };
            if let Some(sound) = state.sound_records.get_mut(&action.sound_id) {
                sound.writes.insert(operation_id, write);
            }
            resolve_space_sound(state, action.sound_id);
        }
        DecodedRoomScopedControlAction::SpaceSoundRemoved(action) => {
            let place = ScopedSpacePlace::of(state, operation);
            if let Some(sound) = state.sound_records.get_mut(&action.sound_id) {
                sound.removals.insert(operation_id, place);
            }
            resolve_space_sound(state, action.sound_id);
        }
        DecodedRoomScopedControlAction::RoleAssigned(action) => {
            let grant = ScopedRoleGrant {
                role_id: Some(action.role_id),
                account_id: action.subject_account_id,
                membership_operation_id: action.subject_membership_operation_id,
                place: ScopedSpacePlace::of(state, operation),
            };
            state.role_grants.insert(operation_id, grant);
        }
        DecodedRoomScopedControlAction::RoleUnassigned(action) => {
            record_role_removal(state, operation, action.assignment_operation_id);
        }
        DecodedRoomScopedControlAction::AdminAppointed(action) => {
            let grant = ScopedRoleGrant {
                role_id: None,
                account_id: action.subject_account_id,
                membership_operation_id: action.subject_membership_operation_id,
                place: ScopedSpacePlace::of(state, operation),
            };
            state.role_grants.insert(operation_id, grant);
        }
        DecodedRoomScopedControlAction::AdminRemoved(action) => {
            record_role_removal(state, operation, action.appointment_operation_id);
        }
        // The link its authorization found its author to own is the one it
        // offers; the acceptance hands it over (ADR 0063).
        DecodedRoomScopedControlAction::OwnershipOffered(action) => {
            if let Ok(from) = state.owned_link(operation) {
                let offer = ScopedOwnershipOffer {
                    from,
                    author: body.author_account_id,
                    heir: action.new_owner_account_id,
                    membership_operation_id: action.new_owner_membership_operation_id,
                };
                state.offers.insert(operation_id, offer);
            }
        }
        DecodedRoomScopedControlAction::OwnershipAccepted(action) => {
            if let Some(offer) = state.offers.get(&action.offer_operation_id) {
                let transfer = ScopedOwnershipTransfer {
                    from: offer.from,
                    old_owner: offer.author,
                    new_owner: offer.heir,
                    membership_operation_id: offer.membership_operation_id,
                    place: ScopedSpacePlace::of(state, operation),
                };
                state.transfers.insert(operation_id, transfer);
            }
        }
        DecodedRoomScopedControlAction::OwnershipOfferClosed(action) => {
            state
                .offer_closes
                .insert(operation_id, action.offer_operation_id);
        }
        // Plain overwrite per field, the rule CategoryUpdated follows; an
        // empty topic clears the topic (ADR 0055 plan slice S41b), and a
        // present icon without one clears the icon (test round 1, T10).
        DecodedRoomScopedControlAction::ChannelUpdated(action) => {
            let channel = body
                .scope
                .channel_id
                .and_then(|channel_id| state.channels.get_mut(&channel_id));
            if let Some(channel) = channel {
                if let Some(name) = action.name {
                    channel.name = name;
                }
                if let Some(topic) = action.topic {
                    channel.topic = (!topic.as_str().is_empty()).then_some(topic);
                }
                if let Some(icon) = action.icon {
                    channel.icon = icon;
                }
                if let Some(chat) = action.ext.chat {
                    channel.chat = chat;
                }
                if let Some(cover) = action.ext.cover {
                    channel.cover = cover.map(|cover| ScopedCoverState {
                        operation_id,
                        cover,
                    });
                }
            }
        }
        // Terminal: the first deletion the fold applies is kept, and a later
        // one changes nothing.
        DecodedRoomScopedControlAction::ChannelArchived(_) => {
            let channel = body
                .scope
                .channel_id
                .and_then(|channel_id| state.channels.get_mut(&channel_id));
            if let Some(channel) = channel {
                channel.archived = channel.archived.or(Some(operation_id));
            }
        }
        DecodedRoomScopedControlAction::SpaceUpdated(action) => {
            if let Some(name) = action.name {
                state.space_name = Some(name);
            }
            if let Some(description) = action.description {
                state.space_description = Some(description);
            }
            if let Some(rating) = action.ext.giphy_rating {
                state.giphy_rating = Some(rating);
            }
            if let Some(banner) = action.ext.banner {
                state.space_banner = banner.map(|cover| ScopedCoverState {
                    operation_id,
                    cover,
                });
            }
        }
        DecodedRoomScopedControlAction::SpaceArchived(_) => {
            state.archived = state.archived.or(Some(operation_id));
        }
        DecodedRoomScopedControlAction::MessagePinned(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                state.pins.entry(channel_id).or_default().insert(
                    operation_id,
                    ScopedPin {
                        message_create_operation_id: action.message_create_operation_id,
                        unpins: BTreeSet::new(),
                    },
                );
            }
        }
        // An unpin ends the pin it names and no other: a pin concurrent with
        // it, of the same message or not, stays live (an observed-remove set).
        DecodedRoomScopedControlAction::MessageUnpinned(action) => {
            let pin = body
                .scope
                .channel_id
                .and_then(|channel_id| state.pins.get_mut(&channel_id))
                .and_then(|pins| pins.get_mut(&action.pin_operation_id));
            if let Some(pin) = pin {
                pin.unpins.insert(operation_id);
            }
        }
        // Plan slice S1: the pin the conflict order makes current -- named
        // precedence, then time, then id -- not whichever folded last. The
        // record's own header names the heads it saw, so only the current
        // ones are kept, never the whole history.
        DecodedRoomScopedControlAction::ChannelAppSet(action) => {
            if let Some(channel_id) = body.scope.channel_id {
                apply_app_pin(state, operation, channel_id, &action);
            }
        }
        // Test round 1, T34: the word filter and its approvals change no
        // state this fold reads; the subject model's state carries them, as
        // it carries the moderation records (P-MODERATION-SCALE).
        DecodedRoomScopedControlAction::WordFilterSet(_)
        | DecodedRoomScopedControlAction::WordFilterEntriesSet(_)
        | DecodedRoomScopedControlAction::AutoModSet(_)
        | DecodedRoomScopedControlAction::AutoModLinkDomainsSet(_)
        | DecodedRoomScopedControlAction::MessageApproved(_)
        | DecodedRoomScopedControlAction::MemberPurged(_)
        | DecodedRoomScopedControlAction::ContentPruned(_)
        | DecodedRoomScopedControlAction::ChannelSlowModeSet(_)
        | DecodedRoomScopedControlAction::NewMemberWaitSet(_)
        | DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_)
        | DecodedRoomScopedControlAction::ThreadCreated(_)
        | DecodedRoomScopedControlAction::ThreadUpdated(_)
        | DecodedRoomScopedControlAction::ForumTagsSet(_)
        | DecodedRoomScopedControlAction::MemberTimedOut(_)
        | DecodedRoomScopedControlAction::SpaceJoinGuardSet(_)
        | DecodedRoomScopedControlAction::OnboardingSet(_)
        | DecodedRoomScopedControlAction::OnboardingAccepted(_)
        | DecodedRoomScopedControlAction::CreationBucketOpened(_)
        | DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
        | DecodedRoomScopedControlAction::Unknown(_) => {}
    }
}

/// Puts the sound `sound_id` among the live ones as its record now resolves
/// it, or takes it out.
fn resolve_space_sound(state: &mut ScopedSpaceState, sound_id: RoomOperationId) {
    let resolved = state
        .sound_records
        .get(&sound_id)
        .and_then(|sound| sound.resolve(sound_id));
    match resolved {
        Some(sound) => {
            state.space_sounds.insert(sound_id, sound);
        }
        None => {
            state.space_sounds.remove(&sound_id);
        }
    }
}

/// Records an unassignment or Admin removal with effect (ADR 0055 plan slice
/// S33a): the role and subject of the grant it names, which its
/// authorization found to have effect.
fn record_role_removal(
    state: &mut ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
    grant_id: RoomOperationId,
) {
    let Some(grant) = state.role_grants.get(&grant_id) else {
        return;
    };
    let removal = ScopedRoleRemoval {
        role_id: grant.role_id,
        account_id: grant.account_id,
        place: ScopedSpacePlace::of(state, operation),
    };
    state
        .role_removals
        .insert(operation.unsigned.operation_id, removal);
}

#[cfg(test)]
#[path = "../scoped_space_tests.rs"]
mod tests;
