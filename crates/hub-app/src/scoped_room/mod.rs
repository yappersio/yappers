//! App-level authoring and in-process admission for the scoped protocol
//! (ADR 0055, plan slices S6 and S10): create a Space and a channel, invite
//! and accept a target, open a device's writer lane, send text and admit
//! already-signed scoped operations from another store without a network
//! session. Every authoring method here signs and admits exactly one new
//! operation locally (through `governance::sign` -- or for writer-lane
//! content `index::require_content` -- and one
//! `hub_store::Store::commit_room_scoped_admission` call); already-signed,
//! externally sourced operations go through
//! [`ScopedRoomUseCases::import_operations`], which delegates to
//! [`ScopedRoomUseCases::admit_batch`] for the full inbound admission
//! pipeline (integrity, historical signature, direct dependencies, S3
//! authorization, one atomic commit -- see the `admission` module). Nothing
//! this module builds or admits is ever committed without first being
//! admitted.
//!
//! `authoring` holds the pure and store-read helpers every method below is
//! built from (scope/proof construction, per-scope author-chain and
//! causal-parent derivation and channel-membership enumeration);
//! `governance` holds each room's governance, which every governance read
//! and every governance record this device signs goes through; `registry`
//! holds the process-local registered authorities, the authority cache
//! (`authority_cache`, ADR 0055 plan slice P3) and the bounded pending
//! buffer `admit_batch` retries against; `admission` holds the S10 inbound
//! admission pipeline itself; `index` the content index every writer-lane
//! operation is judged and stored by (ADR 0055 plan slice S46d).

// Debug log targets of the rank 59 / rank 69 swarm diagnostics.
mod diag;
mod group_calls;
#[cfg(feature = "swarm-hooks")]
mod swarm_coverage;
pub use group_calls::ScopedGroupCall;
mod groups;
pub use groups::{
    ScopedGroupApprovalRequest, ScopedGroupCreated, ScopedGroupInfo, ScopedGroupPreviewMember,
};
mod admission;
pub use admission::{
    ScopedAdmissionPending, ScopedAdmissionPendingReason, ScopedAdmissionRejectReason,
    ScopedAdmissionRejection, ScopedAdmissionReport, ScopedLaneGap, ScopedNewlyAdmitted,
};
// ADR 0055 plan slice S23b2: the local-path attachment use cases -- author
// (`attachment_authoring`) and export (`attachment_export`) -- kept as their
// own siblings of `mod.rs`/`authoring` rather than folded into either: they
// are large enough on their own (streaming encryption, blob-store custody,
// off-executor blocking work) to warrant it, matching how `read_marker` is
// already its own sibling rather than living in `projection` or `mod.rs`.
mod app_carry;
mod app_lane;
mod my_yapps;
pub use app_lane::ChannelAppSync;
pub use my_yapps::{MY_YAPPS_PAGE, MY_YAPPS_SCAN_BUDGET, MyYappPlace, MyYappSession, MyYappsPage};
pub(crate) mod yapp_cleanup;
pub use yapp_cleanup::{
    YAPP_CLEANUP_PAGE, YappCleanupPage, YappCleanupStatus, yapp_cleanup_status,
};
mod app_live;
pub(crate) use app_live::leave_room as leave_app_live_room;
pub use app_live::{APP_LIVE_INBOX_FRAMES, ScopedAppLiveChannel, ScopedAppLiveError};
#[cfg(test)]
mod app_live_tests;
mod app_realtime;
pub(crate) use app_realtime::ScopedAppRealtime;
pub use app_realtime::{
    APP_REALTIME_INBOX_FRAMES, ScopedAppRealtimeChannel, ScopedAppRealtimeError,
};
#[cfg(test)]
mod app_realtime_tests;
mod app_room;
mod app_room_unmirror;
pub use app_carry::ChannelAppCarryFiles;
pub use app_room::{
    AppCarryRequest, ChannelAppCarry, ChannelAppPin, ChannelAppPinRequest, app_bundle_hash,
};
mod attachment_authoring;
pub(crate) use attachment_authoring::repair_scoped_pins_page;
mod attachment_export;
// P-ATTACHMENT-SWARM: the `ObjectHave` notices of who holds which attachment.
mod attachment_holders;
// ADR 0055 plan slice S23c1: the provider-side scoped attachment permit
// decision (grant conditions, reservation, serve-time revalidation) -- kept
// as its own sibling for the same reason `attachment_authoring`/
// `attachment_export` are: a distinct concern from both authoring and the
// read-only projection, even though it leans on the latter for its own
// liveness check.
mod attachment_permit;
pub(crate) mod attachment_release;
pub use attachment_permit::ScopedAttachmentServeStats;
// The Space downloads that wait for a holder, and the task that fetches them
// again.
mod attachment_retries;
pub use attachment_retries::ScopedAttachmentRetryStats;
pub(crate) use attachment_retries::{
    AttachmentRetryRuntime, DmRetryFile, RetryFetchFuture, RetryFile, RetryOutcome, RetryRequest,
    RetrySource, SpaceRetryFile, WaitProgress, begin_waiting, device_shows_online,
    fetched_elsewhere, interrupted, read_again, waits_for_holder,
};
#[cfg(test)]
mod attachment_tests;
mod audience_keys;
mod authoring;
pub mod reporting;
// ADR 0055 plan slice P3: accepted account authorities, cached while their
// store inputs are unchanged, held by `registry::ScopedRoomRuntime`.
mod action_capacity;
mod authority_budget;
mod authority_cache;
#[cfg(test)]
mod authority_cache_tests;
// AS-7 row 25, RV-10: a revoked local device authors nothing.
#[cfg(test)]
mod revoked_local_authoring_tests;
// ADR 0055 plan slice B1a: the release-mode baseline measurement, run by
// hand with `--ignored --exact`, one test at a time.
#[cfg(test)]
mod b1_measurement_tests;
// PERF lane 2026-11-23: the idle-Space cost measurement, run by hand with
// `--ignored --exact`, one Space count per process.
#[cfg(test)]
mod idle_space_cost_tests;
// Plan slice S40: the local account's blocks, as sessions, messages, voice,
// presence and typing read them, and the Yapp card's summary line.
pub(crate) mod blocks;
#[cfg(test)]
mod blocks_tests;
// A whole Space layout built in one go (the Discord template import).
mod blueprint;
#[cfg(test)]
mod blueprint_tests;
// ADR 0055 plan slice S34d: private channels, grants to a member, a role or
// everyone, revokes, read-only channels and joins without channel grants.
#[cfg(test)]
mod channel_access_tests;
// ADR 0055 plan slice S7b1a: granting a channel to every current member one
// by one, which only a private channel still leaves anyone out of.
#[cfg(test)]
mod channel_members;
// ADR 0055 plan slice S41c, decisions 69 to 72: renaming a channel and
// setting its topic, deleting a channel, renaming and deleting the Space.
mod channel_settings;
#[cfg(test)]
mod channel_settings_tests;
// P-SPACE-CHECKPOINTS slice SC4: the Space checkpoints this device writes
// when due, and the attestations it signs, keeps and sends.
mod checkpoint;
// ADR 0055 plan slice S42c's fix: every writer-lane operation judged by its
// channel's whole content, and one channel's fold ceiling contained to it.
#[cfg(test)]
mod content_fold_tests;
// An edit keeps the message's extension region, on write and on read.
#[cfg(test)]
mod edit_extension_tests;
// #220: stable channel, person and role references in message text.
mod text_refs;
#[cfg(test)]
mod text_refs_tests;
// ADR 0055 plan slice M07e1, decision 57: the delivery evidence behind
// the double tick, from authenticated sessions, and the watermarks it raises.
mod delivery;
// ADR 0055 plan slices S31b and S34a, decisions 28 and 33: kick, ban,
// unban and leave, and the loss batches every revocation is authored in --
// a Space revocation and its channel cutoff records as one batch.
mod denial;
#[cfg(test)]
mod denial_tests;
// ADR 0055 plan slice S46f: this device's decrypt worker -- which reactions
// count and which attachments each message references, derived once from
// what it decrypts and kept beside the content index.
mod derived;
mod device_cleanup;
mod device_past;
pub use device_cleanup::ScopedDeviceMessage;
// OR-3: shows content dated ahead of this device's clock once it is due,
// beside each scoped session runtime.
mod due_content;
#[cfg(test)]
mod end_to_end_tests;
// M17 and L4: pays owed join seals and deletes purged content at start and on a timer, beside
// each scoped session runtime.
mod maintenance;
// ADR 0055 plan slice S17b: the issuing device's dialable address a scoped
// invite ticket and a scoped join link carry.
mod endpoint_hint;
// ADR 0055 plan slice S32, decision 20: a channel's key epochs, and
// their rotation when a member loses access.
mod epoch_rotation;
#[cfg(test)]
mod epoch_rotation_tests;
#[cfg(test)]
mod g2_scale_tests;
mod history_backfill;
#[cfg(test)]
mod hostile_receiver_tests;
mod key_bundle;
mod key_bundle_holders;
mod key_bundle_sources;
// ADR 0055 plan slices M11c and M11d, decision 36: live fan-out by
// PlumTree over the room's sessions, the only live fan-out since M11d.
mod gossip;
#[cfg(test)]
mod gossip_tests;
// ADR 0055 plan slice S46m: each room's governance through the subject-model
// evaluator -- admission's stage 2, authoring's headers and every
// governance read.
mod cached_mirror_runtime;
mod governance;
#[cfg(test)]
mod governance_tests;
mod mirror_custody_proof;
// A Space mirror's fetch of the files it does not hold yet.
mod mirror_files;
mod mirror_grants;
// The Space mirror's gate: who may mirror, the local switch keyed on it, a
// revoked mirror, and the presence hint counted only from permitted members.
#[cfg(test)]
mod mirror_gate_tests;
pub(crate) use cached_mirror_runtime::CachedMirrorRuntime;
#[cfg(test)]
pub(crate) use mirror_custody_proof::CachedMirrorRepository;
pub(crate) use mirror_files::{
    MirrorFetchConfig, MirrorFetchFailure, MirrorFetchFuture, MirrorFetched, MirrorFileRequest,
    MirrorFileSource, MirrorFiles,
};
pub use mirror_files::{MirrorFileMode, ScopedMirrorStatus};

// ADR 0055 plan slice S35: the Space's history policy for new members.
mod history;
#[cfg(test)]
mod history_tests;
// ADR 0055 plan slice S46d: the content index writer -- every writer-lane
// operation judged once by its lane position and kept as rows, governance
// changes re-judging only what they change.
mod index;
#[cfg(test)]
mod index_tests;
// ADR 0055 plan slice S34f: a device giving accounts a private channel
// introduces itself to them at once.
#[cfg(test)]
mod introduction_tests;
mod join;
// 6e E2 and E3: the work and surge mode of joins through this device's links.
mod join_catch_up;
mod join_guard;
// ADR 0055 plan slice S25b2, decision 23: creating a join link;
// the session exchange itself lives in `join` and `session_runtime`.
mod join_link;
#[cfg(test)]
mod join_link_tests;
// Test round 1, T8: a link holder's Space join preview, asked of the link's
// device before any join and answered by it.
mod join_preview;
// ADR 0055 plan slice S25b1, decision 23: the join policy and the
// device-local join request book's use cases.
mod join_request;
mod key_wanted;
mod outgoing_join;
pub use outgoing_join::ScopedPendingJoin;
// 0.0.1 test #185: leaving a Space this device holds too little of to sign
// the leave.
mod pending_leave;
pub use pending_leave::ScopedLeaveOutcome;
// 6e E1 (R-SPACE-3): the join request book relayed among the devices that
// may decide it.
mod join_request_relay;
#[cfg(test)]
mod join_request_tests;
#[cfg(test)]
mod join_tests;
// Plan slice S47b (ADR 0039): the display name each member shows the others
// of a Space -- redacted, device-signed member profile cards exchanged over
// the Space's sessions and kept per Space.
mod bot_commands;
// "Add a bot" by code: the bot's verification on its own synced copy.
#[cfg(test)]
mod bot_add_tests;
// Bot interactions: presses, choices and Yapp host calls over the member session.
mod bot_interactions;
#[cfg(test)]
mod bot_interactions_tests;
#[cfg(test)]
mod flood_tests;
mod member_moderation;
#[cfg(test)]
mod member_moderation_tests;
mod member_profiles;
#[cfg(test)]
mod member_profiles_tests;
// P-PRESENCE-SCALE D4: the notices that tell a mentioned member's devices
// of a message naming them, and the fetch they start.
mod mention_notice;
mod sibling_wake;
mod space_wake;
pub(crate) use space_wake::{SpaceWakeAck, SpaceWakeTargetClass};
#[cfg(test)]
mod space_wake_tests;
// ADR 0055 plan slice B1a: phase timers the measurement reads, and the bot
// swarm's CPU by path (`crate::swarm_hooks::cpu_paths`); its session event
// counters serve the scale lab too.
#[cfg(any(test, feature = "scale-lab", feature = "swarm-hooks"))]
pub(crate) mod metrics;
// ADR 0055 plan slice S36a: the local account's standing to kick, ban, unban
// and leave, for the desktop's member list.
mod moderation;
mod moderation_log;
#[cfg(test)]
mod moderation_pacing_tests;
// P-MODERATION-SCALE: slow mode, the new-member wait and the rate limit as an
// honest client keeps them, and a member's purge and a channel's prune.
mod pacing;
// 6e E3: what a newcomer on probation may post.
mod probation;
// Space onboarding: the welcome, rules and questions, and their acceptance.
mod onboarding;
#[cfg(test)]
mod onboarding_tests;
mod purge;
// ADR 0055 plan slice S46g (O3): the channel objects this device holds
// publications without, by entitlement or loss, and whose objects a peer
// may be sent.
mod objects;
// ADR 0055 plan slice S42c, decision 76: pinning, unpinning and listing
// a channel's pinned messages.
mod connected_peers;
mod dashboard;
pub use connected_peers::{ScopedConnectedPeerIdentities, ScopedConnectedPeerIdentity};
mod channel_permissions;
pub use channel_permissions::{
    ScopedCategoryPermissions, ScopedChannelPermissionOverride, ScopedChannelPermissions,
    ScopedPermissionSource,
};
mod pins;
mod threads;
pub use threads::{
    MAX_SCOPED_THREAD_UNREAD, MAX_SIDEBAR_THREADS, ScopedForumTag, ScopedForumTags,
    ScopedSidebarThreads, ScopedThreadLastMessage, ScopedThreadStarted, ScopedThreadSummary,
    ScopedThreadUpdate,
};
mod poll_states;
mod poll_sync;
mod polls;
#[cfg(test)]
mod polls_tests;
mod projection;
#[cfg(test)]
mod threads_tests;
pub use dashboard::{ScopedDashboardChannel, ScopedDashboardParticipant, ScopedSpaceDashboard};
#[cfg(feature = "scale-lab")]
pub use poll_states::{lab_poll_view_reads, lab_poll_view_reads_reset};
pub use polls::{MAX_SCOPED_POLL_VOTERS, ScopedPollOption, ScopedPollView, ScopedPollVotersPage};
#[cfg(test)]
mod projection_tests;
// ADR 0055 plan slice S46g: topic pulls, `WantOps` per lane chain and the
// channel objects a reader holds publications without.
#[cfg(test)]
mod pull_tests;
// ADR 0055 plan slice S42c, decisions 73 to 75: reacting to a message,
// its reactors, and the reaction chips and pinned flag every message read
// carries.
mod reaction_states;
mod reaction_sync;
mod reactions;
#[cfg(test)]
mod reactions_tests;
// ADR 0055 plan slice S7a: local, per-device read markers -- a thin
// use-case layer over `hub_store`'s own room-scoped read-marker table, next
// to `projection` (which it depends on for locating a message's cursor
// position) rather than folded into it, matching how this module already
// keeps authoring (`mod.rs`/`authoring`) and querying (`projection`)
// separate. Tested from `projection_tests`, not its own module, the same
// way `authoring` has no dedicated test module of its own either.
mod read_marker;
// ADR 0055 plan slice S14: the only test module under `scoped_room` that
// runs real Iroh endpoints (`EndpointMode::LocalOnly`) instead of
// `hub_net::scoped_link::MemoryNetwork` -- see that file's own module doc.
// Every test in it is Windows-only, so the module is too.
#[cfg(all(test, windows))]
mod real_iroh_tests;
// ADR 0055 plan slice PB-B: puts relayed admissions on disk off the
// admission path, beside each scoped session runtime.
mod relayed_flush;
// `pub(crate)`: `HubApp` (crate root) names `registry::ScopedRoomRuntime`
// directly in its own struct definition; see that type's own doc comment.
pub(crate) mod registry;
// SYNC-ROBUST SR-A1: single-flight range repair of what live delivery left
// out, and one topic pull at a time across a room's sessions.
mod repair;
// Test round 1, T20: a message answering an earlier one of its channel --
// the reference's authoring checks, an edit keeping it, and its target
// resolved on every read.
mod replies;
#[cfg(test)]
mod replies_tests;
// ADR 0055 plan slice S33b, decision 30: defining, assigning and
// removing roles, and appointing and removing system Admins.
mod roles;
#[cfg(test)]
mod roles_tests;
// ADR 0055 plan slices S37c to S37f: same-account Space sync end to end --
// a new device, a recovered one and a revoked one, the directory's leaves
// and removals, and `JoinAlreadyMember`.
#[cfg(test)]
mod same_account_tests;
// ADR 0055 plan slice S22: local per-channel message search over the
// projection -- its own sibling like `read_marker`, since it only reads.
mod search;
#[cfg(test)]
mod search_tests;
mod session;
mod session_budget;
mod session_runtime;
#[cfg(test)]
mod session_runtime_tests;
#[cfg(test)]
mod session_tests;
// ADR 0055 plan slice S24b, decision 22: the members-only Space
// avatar's authoring, local custody and read -- its own sibling of
// `attachment_authoring`/`attachment_export`/`attachment_permit`/`read_marker`
// for the same reason those already are: a distinct concern riding the same
// attachment content path (see this module's own doc).
mod space_avatar;
#[cfg(test)]
mod space_avatar_tests;
mod space_covers;
#[cfg(test)]
mod space_covers_tests;
// Soundboard S3 (2026-11-18 design, sections 2.3 to 2.5): a Space's sound
// pack -- its records, the clips' custody, permit and holder notices, and
// the pack query -- riding the Space avatar's custody path.
mod space_sounds;
#[cfg(test)]
mod space_sounds_tests;
// ADR 0055 plan slices S37c and S37d, decisions 61, 62 and 67: the
// account's Space directory this device keeps, the Spaces a LEFT from a
// sibling hides, and how this device came to hold each Space.
mod infrastructure;
mod space_directory;
#[cfg(test)]
mod space_message_budget_tests;
// Plan slice S44e (ADR 0055 decisions 77 to 81): who of a Space's
// members is online and when each was last seen -- device-signed presence
// states held in memory and forwarded over the Space's sessions -- and the
// link this device holds with them.
mod space_presence;
pub use space_presence::{ScopedActivityAudience, ScopedContactPresence};
#[cfg(test)]
mod space_presence_tests;
mod sticker_authoring;
#[cfg(test)]
mod sticker_tests;
// ADR 0055 plan slice S34d, decisions 29, 32 and 33: the sweep that
// completes, in a channel, the keys, records and rotations a batch admitted
// from elsewhere could not carry there.
mod sweep;
#[cfg(test)]
mod sweep_tests;
mod sync;
#[cfg(test)]
mod sync_tests;
// Test round T69: the local account's own targeted invites and their
// current lifecycle, for the Invite dialog.
mod targeted_invites;
// `pub(crate)`: `account_protocol_server::sibling_protocol_tests` (outside
// this module) reaches this test-only helper across the same boundary
// `sync::room_network::test_support` already crosses for its own callers;
// see that module's own doc comment. Not part of this crate's public API.
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
// Plan slice S45b (ADR 0055 decisions 82 and 83): who is typing in
// which text channel -- device-signed signals held in memory for seconds and
// forwarded over the Space's sessions to the channel's readers.
mod typing;
#[cfg(test)]
mod typing_tests;
// P-PRESENCE-SCALE D2 and section 5: what this device has on screen, the
// channel each session peer views, and the viewers of a channel.
mod viewing;
// Plan milestone M12, slice V5b (ADR 0055 decisions 43, 48 and 50):
// this device's voice links to the other participants of its voice channel,
// and the voice session its attached media runs over them.
mod voice_links;
#[cfg(test)]
mod voice_links_tests;
// P-VOICE-FORWARDERS: large calls end to end, many devices in one process.
#[cfg(test)]
mod voice_forward_tests;
// Plan milestone M12, slice V4 (ADR 0055 decisions 43 and 45): who is
// in which voice channel -- device-signed voice states held in memory and
// forwarded over the room's sessions to the channel's readers -- and this
// device's own joins, leaves and flags.
mod voice_presence;
#[cfg(test)]
mod voice_presence_tests;
// Soundboard S3 (2026-11-18 design, section 1.4): what a Space voice
// call's soundboard reads of the Space.
mod voice_soundboard;
// Test round 1, T34: the Space's word filter -- masking, holding for review
// and blocking by a signed Space rule every member enforces -- and its review
// queue.
mod word_filter;
// AutoMod (2026-11-27): the link filter, mention limit and spam counters
// beside the word filter, under the same signed Space governance.
mod automod;
// Bounded, opt-in fault-run metadata; absent from shipped builds.
#[cfg(feature = "swarm-hooks")]
mod sync_trace;
// SYNC-ROBUST (SR-A2): a session's writer queue -- bounded classes with
// declared overflow actions, none of which closes the session -- and the
// task that owns its send stream.
mod writer;

pub use attachment_authoring::{
    SCOPED_ATTACHMENT_MAX_FILE_BYTES, ScopedAttachmentPinRepair, ScopedOutgoingAttachment,
    ScopedStagedAttachments, scoped_attachment_caption,
};
pub use attachment_export::{ScopedAttachmentExportOutcome, ScopedAttachmentInspection};
pub use endpoint_hint::ScopedEndpointHint;
pub use join::{
    SCOPED_JOIN_FRAME_READ_TIMEOUT, SCOPED_JOIN_FRAME_WRITE_TIMEOUT, ScopedJoinError,
    establish_and_join_scoped_session,
};
pub use join_guard::{JoinWorkError, ScopedJoinGuardStatus};
pub(crate) use join_link::join_link_closed;
pub use join_link::{ScopedJoinLinkCreateError, ScopedJoinLinkOptions, ScopedJoinLinkSummary};
pub use join_preview::{
    ScopedJoinLinkKind, ScopedJoinPreview, ScopedJoinPreviewDetails, ScopedJoinPreviewLink,
    ScopedJoinPreviewStatus, ScopedJoinPreviewer, ScopedPreviewDial,
};
pub use onboarding::{
    ScopedOnboarding, ScopedOnboardingDraft, ScopedOnboardingOption, ScopedOnboardingQuestion,
    ScopedOnboardingStatus,
};
pub use probation::ScopedNewcomerRestriction;
// `pub(crate)`: `crate::account_protocol_server` answers previews on its
// router and `crate::account_network_runtime` keeps the asking side's
// answers (test round 1, T8).
pub use blueprint::{
    BlueprintBuilt, BlueprintCategory, BlueprintChannel, BlueprintChannelKind,
    BlueprintChannelPermissions, BlueprintMissing, BlueprintOverride, BlueprintPart, BlueprintRole,
    BlueprintTarget, SpaceBlueprint,
};
pub use bot_commands::ScopedBotCommands;
pub(crate) use bot_commands::{ScopedBotCommandsReference, custody_own_bot_commands};
pub use bot_interactions::{
    BOT_INTERACTION_TIMEOUT_MS, BotCallWaiter, BotHostDeclarations, BotHostStatus,
    BotInteractionEvent, BotInteractionEventKind, BotInteractionOutcome, BotMethodCounts,
    BotReplyAnswer, HostValueKind, YappMethodRule, YappParamSpec,
};
pub use denial::{ScopedMassDenial, ScopedMassDenialReport, ScopedMassSkip};
pub(crate) use join_preview::{ScopedJoinPreviewCache, attach_join_preview_server};
pub use join_request::{
    ScopedJoinRequestError, ScopedJoinRequestRecorded, ScopedJoinRequestSummary,
};
pub use member_moderation::ScopedJoinGuard;
pub use member_profiles::ScopedMemberPhoto;
pub(crate) use member_profiles::{
    ScopedMemberPhotoReference, custody_own_member_photo, local_automated, member_automated,
};
pub use moderation::{ScopedSpaceBan, ScopedSpaceModeration};
pub use moderation_log::{
    ScopedModerationLogCursor, ScopedModerationLogPage, ScopedModerationLogRow,
};
pub use pacing::{ScopedSendPace, ScopedSendPacing, ScopedSendWait};
pub use pins::{MAX_SCOPED_PINNED_PAGE_MESSAGES, ScopedPinnedPage};
pub use projection::{
    MAX_SCOPED_CHANNEL_UNREAD_COUNT, MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedAttachmentState,
    ScopedAttachmentWait, ScopedCategorySummary, ScopedChannelSummary, ScopedMemberPresence,
    ScopedMessageAfterCursor, ScopedMessageAroundPage, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessageCursor, ScopedMessageDelivery, ScopedMessageExpression,
    ScopedMessagePage, ScopedMessagePageRequest, ScopedMessageReply, ScopedMessageView,
    ScopedOwnershipOfferSummary, ScopedPeerLink, ScopedProjectionError, ScopedReactionSummary,
    ScopedReplyState, ScopedRoleSummary, ScopedSpaceAvatarSummary, ScopedSpaceMember,
    ScopedSpaceMemberPage, ScopedSpaceMemberSearchPage, ScopedSpaceSummary, ScopedStickerPackItem,
    ScopedSyncingSpace, ScopedSyncingState, ScopedVoiceLinkRetry, ScopedVoiceLinkState,
    ScopedVoiceLinkStatus, ScopedVoiceParticipant,
};
pub use purge::{ScopedPrunePreview, ScopedPurgePreview, ScopedPurgeWindow};
pub use reactions::{MAX_SCOPED_MESSAGE_REACTORS, MAX_SCOPED_REACTION_CHIPS};
pub use read_marker::ScopedReadMarkerError;
pub(crate) use read_marker::adopt_sibling_reads;
pub use roles::ScopedRoleLook;
pub use search::{
    MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS, ScopedMessageSearchCursor, ScopedMessageSearchError,
    ScopedMessageSearchPage,
};
pub use session::{
    EstablishedScopedSession, SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT,
    SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT, SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
    ScopedSessionError, ScopedSessionVisibility, scoped_session_accept, scoped_session_initiate,
};
pub use space_avatar::ScopedSpaceAvatarImage;
pub(crate) use space_covers::ScopedCoverReference;
pub use space_covers::ScopedCoverSummary;
pub(crate) use space_covers::release_settled_image_uploads;
pub use space_sounds::{ScopedSpaceSoundAdded, ScopedSpaceSoundSummary};
pub use targeted_invites::{ScopedTargetedInvitePage, ScopedTargetedInviteRow};
pub use text_refs::{ScopedTextReference, ScopedTextReferenceTarget};
pub use typing::ScopedTypingChange;
// `pub(crate)`: the avatar-fetch counterpart of `projection::scoped_message_view`
// -- `crate::scoped_attachment_fetch` (outside `scoped_room`) resolves the
// Space's current avatar ciphertext identity through this, never through its
// own copy of `authoring`; not part of this
// crate's own public API.
pub(crate) use space_avatar::ScopedSpaceAvatarReference;
// `pub(crate)`: the Space-sound counterpart of `ScopedSpaceAvatarReference`,
// which `crate::scoped_attachment_fetch` fetches a clip against.
pub(crate) use space_sounds::ScopedSpaceSoundReference;
// `pub(crate)`: `crate::account_network_runtime` (outside this module)
// names this per-account runtime directly in its own struct definition and
// starts/stops it the same way it already does for every other background
// runtime; it is not part of this crate's own public API, the same
// visibility every other such runtime already has.
#[cfg(any(test, feature = "scale-lab"))]
pub(crate) use session_runtime::SessionBudgetSnapshot;
pub(crate) use session_runtime::{
    ScopedAttachmentProvider, ScopedRoomSessionClient, ScopedRoomSessionRuntime,
};
// `pub(crate)`: account sync (`crate::sync::network`, outside this module)
// holds only a `&HubApp` and compares the Space directory around a sync.
pub use infrastructure::{SpaceRelayTrust, canonical_space_relays};
pub(crate) use infrastructure::{space_relay_choice, space_relay_wakes};
pub(crate) use space_directory::{
    RecoverableSpace, departed_here, local_space_directory, recoverable_spaces,
};
// `ScopedInviteRedemptionError` (unlike the runtime itself) is `pub`: ADR
// 0055 plan slice S15's `ScopedRoomSessionRuntime::redeem_invite` has no
// public caller yet (that is S7's desktop routing, still unbuilt -- see
// that method's own doc), but this is the one piece of its surface such a
// caller will need to name, so it is re-exported here and from this
// crate's own root the same way `ScopedJoinError`/`ScopedSessionError`
// already are.
pub use automod::{
    AUTOMOD_DOMAIN_MAX, AUTOMOD_EXEMPT_ROLES_MAX, AUTOMOD_MENTION_MAX, AUTOMOD_RATE_MAX,
    AUTOMOD_REPEAT_MAX, AUTOMOD_REPEAT_WINDOW_MAX_SECONDS, ScopedAutoMod, ScopedAutoModReason,
    ScopedAutoModRule, normalize_domain_input,
};
pub use session_runtime::{
    ScopedInviteRedemptionError, ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError,
};
pub(crate) use sync::ScopedMemberInviteError;
#[cfg(feature = "scale-lab")]
pub(crate) use sync::lab_history_page;
pub use sync::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, SCOPED_SYNC_BUSY_RETRY_AFTER_MS,
    SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS, ScopedAttachmentPermitGrant,
    ScopedAttachmentPermitRequestError, ScopedSyncError, ScopedSyncHandle, spawn_scoped_sync,
};
pub use voice_links::{
    ScopedVoiceCallFull, ScopedVoiceCallNotice, ScopedVoiceCallStatus, ScopedVoiceMediaError,
};
pub use word_filter::{
    MAX_SCOPED_HELD_MESSAGES, SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS, ScopedHeldMessage,
    ScopedMessageReview, ScopedOutgoingTextCheck, ScopedWordFilter, ScopedWordFilterRule,
};
// `pub(crate)`: `HubApp` (crate root) holds this device's voice links, and
// `crate::account_protocol_server` hands them the voice link transport of
// the shared router (plan slice V5b).
pub(crate) use voice_links::{
    ScopedVoiceLinks, attach_voice_link_transport, detach_voice_link_transport, voice_link_capacity,
};

use self::index::PermissionTarget;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::{
        ChannelMessageBody, ChannelMessagePayload, ChannelMessagePayloadExt, ChannelMessageText,
        TextRef, valid_text_refs,
    },
    channel_object::{
        ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_room_scoped_message_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    channel_tombstone::ChannelMessageTombstone,
    codec::encode_canonical_body,
    direct_message::PollMarker,
    giphy::{ChannelMessageGif, GiphyGif},
    governance::GovernanceEnvelope,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, IrohEndpointId, ManifestId, RoomCategoryId,
        RoomChannelId, RoomId, RoomMessageId, RoomOperationId,
    },
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room::RoomName,
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::RoomScopeKind,
    room_scoped_control::{
        RoomCategoryArchivedAction, RoomCategoryCreatedAction, RoomCategoryCreatedKind,
        RoomCategoryUpdatedAction, RoomChannelAccessGrantedAction, RoomChannelAccessGrantee,
        RoomChannelAccessMode, RoomChannelAccessRevokedAction, RoomChannelCreatedAction,
        RoomChannelCreatedKind, RoomChannelPlacementSetAction, RoomChannelType, RoomIconId,
        RoomScopedControlAction, RoomScopedGenesisIdBody, RoomScopedJoinPolicy,
        RoomSpaceCreatedAction, RoomSpaceCreatedKind, RoomSpaceJoinPolicySetAction,
        RoomTargetInviteAcceptanceAction, RoomTargetInviteAction,
        RoomTargetInviteCancellationAction, RoomTargetInviteExt, default_room_target_invite_expiry,
        derive_room_scoped_room_id,
    },
    room_scoped_governance::GovernanceRecord,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    room_scoped_support::RoomScopedSupportOperation,
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::WireVersion,
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{
    AcceptedRoomAccountAuthority, ContentNeed, GovernanceInput, GovernanceState, GovernanceView,
    LaneChainId, ScopedAuthorization, ScopedChannelKeyEpoch, ScopedRejectReason,
};
use hub_store::{RoomScopedAdmissionBatch, RoomScopedAdmissionObject};

use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

const GOVERNANCE_PAGE_SIZE: usize = 512;
/// M17: the owed join seals one drain pays at most.
const OWED_JOIN_SEALS_PAGE: usize = 16;

/// S5: what one pass made of an owed join-seal row.
enum OwedSealOutcome {
    Paid,
    /// The room is gone, so nothing is owed.
    Cleared,
    /// The failure may pass by itself; the row waits for its next backoff.
    Transient(ScopedRoomError),
    /// The local account can no longer seal, or the joiner is not a member; counted toward the
    /// drop.
    Definitive(&'static str),
}

/// P-RANGED-HISTORY: how old a writer lane's last anchor may grow while it
/// writes before [`ScopedRoomUseCases::anchor_lane`] anchors it again: one
/// day, so a chain is held from at most about a day before a joiner's
/// history window starts.
const ANCHOR_REFRESH_MS: u64 = 86_400_000;
/// A1 (2026-11-16): a lane also anchors again once its last anchor lies this
/// many operations below its tip, so a segment (the run from its anchor to
/// the position below the next anchor) fits one history page and the newest
/// message of any author is one round trip away.
const ANCHOR_EVERY_OPERATIONS: u64 = 24;

/// SW-4b: the devices of a content's author a fetch dials one by one
/// ([`ScopedRoomUseCases::content_author_devices`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContentAuthorDevices {
    /// Whether the author is the local account: its devices are siblings.
    pub(crate) own_account: bool,
    /// The uploading device first, then the others; never this device.
    pub(crate) devices: Vec<DeviceId>,
}

/// Result of [`ScopedRoomUseCases::create_space`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSpaceCreated {
    pub room_id: RoomId,
    pub genesis_operation_id: RoomOperationId,
}

/// G15: an out-of-band invite ticket, carrying the complete signed
/// `TARGET_INVITE_CREATED` operation plus the issuing device's dialable
/// address ([`ScopedEndpointHint`], ADR 0055 plan slice S17b) -- its endpoint
/// id, direct addresses and relay URLs, never the id alone, which nothing
/// resolves without discovery. [`ScopedRoomUseCases::invite`] is pure
/// authoring with no network runtime to read a live address from, so it
/// leaves `issuer_endpoint_hint` empty; the device sharing the ticket
/// attaches its own before it leaves the process (the desktop resolves it
/// through the account network runtime before it authors anything), and a
/// ticket travels as text ([`crate::ScopedInviteLink`]) only with one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedInviteTicket {
    pub room_id: RoomId,
    pub invite_operation: SignedRoomScopedOperation,
    pub issuer_endpoint_hint: Option<ScopedEndpointHint>,
}

/// Result of [`ScopedRoomUseCases::send_text`] or
/// [`ScopedRoomUseCases::edit_text`] (ADR 0055 plan slice S21): the
/// resulting `MESSAGE` operation's own id, and the logical message's id --
/// unchanged by an edit, since [`ScopedRoomUseCases::edit_text`] always
/// reuses its original create's own message identity (see that method's
/// own doc for exactly why that is what makes an edit an edit rather than a
/// second, unrelated message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageSent {
    pub message_id: RoomMessageId,
    pub operation_id: RoomOperationId,
}

/// What [`ScopedRoomUseCases::send_text_completing_send`] did for a send
/// request (FE-02): the message the request committed, and whether this call
/// authored it or a receipt of an earlier commit answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedRequestSent {
    pub sent: ScopedMessageSent,
    /// This call authored and committed the message; false when the request
    /// had committed already and its receipt answered.
    pub authored: bool,
}

/// The neighbour(s) a channel should land between after
/// [`ScopedRoomUseCases::move_channel`] (ADR 0055 plan slice S20), naming
/// siblings by id rather than a caller-computed
/// [`hub_core::fractional_index::OrderKey`] -- a UI knows "put this channel
/// after #general", never a byte string, so `move_channel` computes the
/// fresh key itself from whichever of these two are named. Both must name a
/// channel currently in the *same target bucket* `move_channel`'s own
/// `category_id` argument names (the same category, or both uncategorised,
/// using the exact "reads as uncategorised" resolution
/// [`ScopedRoomUseCases::channels`] itself applies) -- naming one from a
/// different bucket is refused
/// ([`ScopedRoomError::ChannelNeighborWrongBucket`]), never silently
/// reinterpreted.
///
/// - `after: None, before: None` -- the sole channel in an empty bucket, or
///   simply "I do not care where amongst today's current siblings this
///   lands": seeded with [`hub_core::fractional_index::OrderKey::first`].
/// - `after: Some(x), before: None` -- append at the end, immediately after
///   `x`: [`hub_core::fractional_index::OrderKey::after`].
/// - `after: None, before: Some(y)` -- insert at the very start, immediately
///   before `y`: [`hub_core::fractional_index::OrderKey::before`].
/// - `after: Some(x), before: Some(y)` -- insert strictly between the two:
///   [`hub_core::fractional_index::OrderKey::between`]. This module trusts
///   that `x` and `y` are the caller's own current visual neighbours; it
///   only checks that both sit in the target bucket, not that nothing else
///   already sorts between their keys, since a fractional key generated
///   between two stale neighbours is still a value strictly between them --
///   exactly what was asked for -- even if the caller's view of the list was
///   briefly out of date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedChannelNeighbors {
    pub after: Option<RoomChannelId>,
    pub before: Option<RoomChannelId>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScopedRoomError {
    #[error(transparent)]
    PinStore(#[from] hub_store::ContentPinStoreError),
    /// Webxdc S5: the local mini app store refused.
    #[error(transparent)]
    Webxdc(#[from] hub_store::WebxdcStateError),
    /// Webxdc S5: the mini app instance is not a channel instance this device holds.
    #[error("mini app instance is not in this channel")]
    AppInstanceNotFound,
    /// Webxdc S5: a mini app update that is not JSON text, is over its bounds, or an app
    /// message that does not name exactly one bundle.
    #[error("mini app update or app message is invalid")]
    InvalidAppUpdate,
    /// This device holds its whole share of the channel Yapp (hostile audit YI-2,
    /// `WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`): nothing is signed or sent.
    #[error("the Yapp's stored updates are full")]
    AppStorageFull,
    /// Webxdc S5: the mini app bundle is not downloaded on this device yet.
    #[error("the mini app bundle is not downloaded")]
    AppBundleNotDownloaded,
    /// Webxdc S6: the app room's bundle does not match its pin's hash or length; it never runs.
    #[error("the mini app bundle does not match its pin")]
    AppBundleMismatch,
    /// Another pin became current than the one the new pin was made from; nothing is signed.
    #[error("the app room's pin changed meanwhile")]
    AppPinChanged,
    /// A mini app bundle larger than the host reads (`webxdc::MAX_BUNDLE_BYTES`, 10 MiB): a
    /// pin naming one is refused before anything is signed, and one already named never runs.
    #[error("the mini app bundle is larger than 10 MB")]
    AppBundleTooLarge,
    /// Multi-account Seeder: this app serves only and authors nothing
    /// ([`crate::HubApp::serving_only`]).
    #[error("this account is not in use here and authors nothing")]
    ServingOnly,
    #[error("The Space directory is full ({limit} Spaces). Leave a Space to join another.")]
    SpaceLimitReached { limit: usize },
    #[error("local action admission changed; retry")]
    ActionAdmissionUnavailable,
    #[error("writer chain retained hostile evidence capacity {limit} reached")]
    HostileChainCapacity { limit: usize },
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("local account governance or manifest could not be validated")]
    AccountAuthorityUnavailable,
    #[error("scoped room {room_id:?} genesis has not been admitted locally")]
    SpaceNotFound { room_id: RoomId },
    #[error(
        "no accepted account authority is registered for room {room_id:?} account {account_id:?}"
    )]
    AuthorityUnavailable {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// `account_id` does not read `channel_id` (ADR 0055 plan slice S34d):
    /// no access source reaches it there -- the owner, the Admin class, a
    /// live member, role or everyone grant -- or this device does not know
    /// the channel, as a member outside a private channel never does.
    #[error("room {room_id:?} channel {channel_id:?} is not readable by account {account_id:?}")]
    NoChannelAccess {
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    },
    /// SPC-02: the local member's device has not finished its first exchange in this Space since
    /// it started, so a channel it cannot read yet may still arrive. Not a denial: the read asks
    /// again once the exchange completes.
    #[error("room {room_id:?} channel {channel_id:?} is still catching up")]
    ChannelCatchingUp {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// ADR 0055 plan slice S34d: [`ScopedRoomUseCases::revoke_channel_access`]'s
    /// own refusal when `grant_operation_id` names no live access grant of
    /// `channel_id` in this device's local state -- unknown here, without
    /// effect, or already revoked -- the same "names nothing to act on"
    /// shape [`Self::RoleNotFound`] gives a role.
    #[error(
        "room {room_id:?} channel {channel_id:?} has no live access grant {grant_operation_id:?}"
    )]
    ChannelAccessGrantNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        grant_operation_id: RoomOperationId,
    },
    /// ADR 0055 plan slice S7a: the local account is not (or is no longer)
    /// a member of this Space, per [`hub_room::GovernanceState::is_member`].
    /// Used by [`ScopedRoomUseCases::space_members`], the same typed-refusal
    /// shape [`Self::NoChannelAccess`] already gives a channel-level query
    /// with no standing to ask. Since ADR 0055 plan slice S31b also every
    /// authoring method's own refusal, before anything is signed, for a
    /// device whose account a kick, ban or leave removed
    /// (`authoring::require_space_member`), and the refusal to kick, or grant
    /// channel access to, an account that is not currently a member -- then
    /// naming that account rather than the local one, as ADR 0055 plan slice
    /// S33b's role and Admin use cases do for a subject that is no member.
    #[error("room {room_id:?} account {account_id:?} is not a member of the Space")]
    NotSpaceMember {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S31b, decision 28: an effective ban holds
    /// `account_id` (`hub_room::GovernanceState::is_banned`) -- refused,
    /// before anything is signed, for an invite naming it, its own
    /// acceptance, a join request it makes, and a second ban of it. Only an
    /// unban observing every such ban ([`ScopedRoomUseCases::unban_member`])
    /// lets the account be invited again.
    #[error("room {room_id:?} account {account_id:?} is banned from the Space")]
    AccountBanned {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S31b: [`ScopedRoomUseCases::unban_member`]'s own
    /// refusal when no ban of `account_id` is in force in this device's
    /// local state -- there is nothing to lift, the same "names nothing to
    /// act on" shape [`Self::InviteNotFound`] gives a cancellation.
    #[error("room {room_id:?} account {account_id:?} has no ban in force to lift")]
    NotBanned {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S33b, decision 30: `role_id` names no role
    /// that stands in this device's local state -- never defined here, its
    /// definition without effect, or deleted -- refused before anything is
    /// signed by every role use case that names a role, the same "names
    /// nothing to act on" shape [`Self::InviteNotFound`] gives a cancellation.
    #[error("room {room_id:?} has no role {role_id:?}")]
    RoleNotFound {
        room_id: RoomId,
        role_id: RoomOperationId,
    },
    /// ADR 0055 plan slice S33b: [`ScopedRoomUseCases::assign_role`]'s own
    /// refusal when `account_id` already holds the role. The reducer would
    /// admit a second assignment, which changes nothing, so refusing it is
    /// the use case's own job, like a second ban's [`Self::AccountBanned`].
    /// Space onboarding: a draft or an answer the onboarding cannot take --
    /// a role that is no standing role of the Space, carries more than
    /// taking part or is not offered, or text the record refuses.
    #[error("the onboarding draft or answer is not valid")]
    OnboardingInvalid,
    /// Space onboarding: the onboarding was turned off or asks a newer
    /// version than the one the member accepted; the flow reloads.
    #[error("the Space's onboarding changed")]
    OnboardingChanged,
    #[error("room {room_id:?} account {account_id:?} already holds the role")]
    RoleAlreadyAssigned {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S33b: [`ScopedRoomUseCases::unassign_role`]'s own
    /// refusal when `account_id` holds the role through no assignment in
    /// force here -- there is nothing to take away, as for [`Self::NotBanned`].
    #[error("room {room_id:?} account {account_id:?} does not hold the role")]
    RoleNotAssigned {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S33b: [`ScopedRoomUseCases::appoint_admin`]'s own
    /// refusal when `account_id` already is a system Admin here.
    #[error("room {room_id:?} account {account_id:?} is already an Admin")]
    AlreadyAdmin {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// ADR 0055 plan slice S33b: [`ScopedRoomUseCases::remove_admin`]'s own
    /// refusal when `account_id` is no system Admin here.
    #[error("room {room_id:?} account {account_id:?} is not an Admin")]
    NotAdmin {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// Plan slice V4: [`ScopedRoomUseCases::join_voice`]'s refusal, before
    /// anything is signed, when `account_id` has no voice standing in
    /// `channel_id` (ADR 0055 decision 43,
    /// [`hub_room::GovernanceState::voice_standing`]): the channel is no
    /// voice channel this device knows, the account does not read it, or it
    /// lacks `join_voice`.
    #[error("room {room_id:?} account {account_id:?} may not join voice channel {channel_id:?}")]
    NoVoiceStanding {
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    },
    /// [`ScopedRoomUseCases::set_voice_video`]'s refusal to turn on a camera
    /// for an account that may not stream in the voice channel.
    #[error("room {room_id:?} account {account_id:?} may not stream in channel {channel_id:?}")]
    NoStreamStanding {
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    },
    /// P-VOICE-FORWARDERS: [`ScopedRoomUseCases::join_voice`]'s refusal,
    /// before anything is signed, when the call cannot take this device.
    #[error("voice channel {channel_id:?} of room {room_id:?} is full: {reason:?}")]
    VoiceCallFull {
        room_id: RoomId,
        channel_id: RoomChannelId,
        reason: ScopedVoiceCallFull,
    },
    /// Plan slice V4: [`ScopedRoomUseCases::set_voice_flags`]'s refusal when
    /// this device is in no voice channel.
    #[error("this device is in no voice channel")]
    NotInVoiceChannel,
    /// Plan slice V4: the wall clock a voice state is stamped with is
    /// unavailable.
    #[error("the system clock is unavailable")]
    ClockUnavailable,
    #[error("scoped room lock registry is unavailable")]
    RoomLockUnavailable,
    /// SW-16: the store opened its database again in place after an I/O
    /// error while this change of the room's governance had not landed; it
    /// rested on records the reopen may have lost, so nothing of it lands.
    #[error("the store reopened its database before this change landed")]
    StoreReopened,
    #[error("device author sequence is exhausted for this scope")]
    AuthorSequenceExhausted,
    #[error("key grant sequence is exhausted for this grantor/target device pair")]
    GrantSequenceExhausted,
    #[error("room {room_id:?} is not a group")]
    NotGroup { room_id: RoomId },
    #[error("another call is still active")]
    AlreadyInCall,
    #[error("room {room_id:?} channel {channel_id:?} has no admitted channel key epoch yet")]
    NoChannelKeyEpoch {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    #[error(
        "room {room_id:?} channel {channel_id:?} epoch {epoch_id:?} key is not yet available to this device"
    )]
    ChannelEpochKeyUnavailable {
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    },
    #[error("target invite expiry window overflowed")]
    InviteExpiryOverflow,
    /// ADR 0055 plan slice S19: [`ScopedRoomUseCases::cancel_invite`]'s own
    /// typed refusal for an `invite_operation_id` this device's local Space
    /// state does not know as an invite at all
    /// ([`hub_room::GovernanceState::invite`] returns `None`) -- caught
    /// from local state alone, before anything is authored or signed.
    /// Deliberately distinct from [`Self::Pending`]: the S3 reducer's own
    /// `authorize_target_invite_cancelled` answers `Pending` for an
    /// operation ID it cannot resolve at all, which means "retry once
    /// evidence arrives" and would wait on it forever against an ID that is
    /// simply wrong. A caller can only ever have an `invite_operation_id`
    /// to cancel by already having observed that invite locally (a Space
    /// member list, an issued-invite list), so an ID this device's own
    /// state cannot resolve at all is always a permanent error, never a
    /// transient one -- and every *known* invite, open, cancelled or
    /// accepted, is already exactly named by one of this enum's other
    /// variants ([`Self::Rejected`] wrapping the reducer's own
    /// `TargetInviteAlreadyCancelled`/`TargetInviteAlreadyAccepted`).
    #[error("room {room_id:?} has no invite {invite_operation_id:?}")]
    InviteNotFound {
        room_id: RoomId,
        invite_operation_id: RoomOperationId,
    },
    #[error("newly authored scoped operation was not admitted: pending on {missing} dependencies")]
    Pending { missing: usize },
    #[error("newly authored scoped operation was rejected: {0}")]
    Rejected(#[from] ScopedRejectReason),
    /// ADR 0055 plan slice S20: [`ScopedRoomUseCases::move_channel`] was
    /// given neighbours that no longer sort in that order, or no longer sit
    /// next to each other where the move had to respace its siblings,
    /// because a concurrent move changed one of them since the caller read
    /// the list (see that method's own doc); or every gap between them is
    /// hemmed in by channels this account does not read, whose keys it
    /// cannot change, too tightly to fit a key (a crowded spot among
    /// channels it reads is respaced instead). Creating a channel or a
    /// category never fails this way. Retrying with the same neighbours
    /// fails again, so this is a typed refusal,
    /// never a panic and never a silent fallback to some other position the
    /// caller did not ask for. The caller should re-read the current order
    /// and retry against freshly resolved neighbours.
    #[error("room {room_id:?}: no order key is available for the requested position")]
    OrderKeyBoundReached { room_id: RoomId },
    /// ADR 0055 plan slice S20: [`ScopedRoomUseCases::move_channel`]'s own
    /// typed refusal when a named neighbour
    /// ([`ScopedChannelNeighbors::after`]/[`ScopedChannelNeighbors::before`])
    /// does not resolve to any channel this device's local state has
    /// admitted at all -- caught before anything is authored or signed, the
    /// same "resolve against local state first" shape [`Self::InviteNotFound`]
    /// already uses for a caller-supplied reference this reducer would
    /// otherwise answer with an unresolvable `Pending`. Distinct from
    /// [`Self::ChannelNeighborWrongBucket`] (the channel is known, just not
    /// a sibling of the target position) -- see that variant's own doc for
    /// why the two are not folded into one.
    #[error(
        "room {room_id:?} has no locally admitted channel {neighbor_channel_id:?} to anchor a move against"
    )]
    UnknownChannelNeighbor {
        room_id: RoomId,
        neighbor_channel_id: RoomChannelId,
    },
    /// ADR 0055 plan slice S20: [`ScopedRoomUseCases::move_channel`]'s own
    /// typed refusal when a named neighbour is a real, locally known
    /// channel, but its own *resolved* placement bucket -- exactly what
    /// [`ScopedRoomUseCases::channels`]'s projection would currently show
    /// it grouped under -- is not the same bucket this move targets. A
    /// neighbour must already be a sibling of the position being
    /// requested: accepting one from a different bucket would generate a
    /// key fractional to the wrong list, silently misplacing the moved
    /// channel relative to what the caller actually asked for. Never
    /// reinterpreted as "ignore this side and use the other neighbour
    /// instead" -- the caller gets a precise refusal naming exactly which
    /// neighbour was the problem, and chooses how to retry, rather than a
    /// best-effort guess.
    #[error(
        "room {room_id:?} channel {neighbor_channel_id:?} is not currently in the move's target bucket"
    )]
    ChannelNeighborWrongBucket {
        room_id: RoomId,
        neighbor_channel_id: RoomChannelId,
    },
    /// ADR 0055 plan slice S21: [`ScopedRoomUseCases::edit_text`]/
    /// [`ScopedRoomUseCases::delete_message`]'s own typed refusal for a
    /// `create_operation_id` this device's local state resolves no
    /// admitted `MESSAGE_CREATED` for, anywhere in this channel -- caught
    /// from local state before anything is authored or signed, the same "a
    /// caller can only ever have this id by already having observed it
    /// locally" shape [`Self::InviteNotFound`] already documents for the
    /// analogous Space-level case. A stale, foreign or mistyped id, or one
    /// this device has simply not synced yet; deliberately not the
    /// reducer's own `Pending`, which would wait forever against an id
    /// that may never actually arrive as the create either of those
    /// methods needs.
    #[error(
        "room {room_id:?} channel {channel_id:?} has no locally admitted message {operation_id:?}"
    )]
    MessageNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    },
    /// ADR 0055 plan slice S28b: [`ScopedRoomUseCases::edit_text`]/
    /// [`ScopedRoomUseCases::delete_message`]'s own typed refusal for a
    /// message this device's local state already reads as deleted -- caught
    /// before anything is authored or signed. A user-facing rule of this
    /// app's own, not an admission verdict: the S3 reducer admits an edit of
    /// a deleted message (which never reads) and a second tombstone (a
    /// no-op), so that its fold never depends on the order they arrive in,
    /// which is exactly why authoring has to refuse them itself.
    /// docs/design/threads.md: no thread of the channel stands on that
    /// message, or the message cannot start one.
    #[error("the thread is not in this channel")]
    ThreadNotFound,
    /// The thread is archived, locked or hidden, and the account does not
    /// manage threads.
    #[error("the thread is closed")]
    ThreadClosed,
    /// A forum that requires a tag refuses a post with none.
    #[error("this forum needs a tag on every post")]
    ForumTagRequired,
    #[error("room {room_id:?} channel {channel_id:?} message {operation_id:?} is already deleted")]
    MessageAlreadyDeleted {
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    },
    /// Test round 1, T20: a reply's own refusal, before anything is signed,
    /// for a target this device stores in another channel -- or room -- or
    /// as anything but a message's create. A reply answers a message of its
    /// own channel only; one to a target this device does not store at all
    /// is not refused (see `replies`' module doc).
    #[error(
        "room {room_id:?} channel {channel_id:?} has no message {target_operation_id:?} to answer"
    )]
    ReplyTargetOutsideChannel {
        room_id: RoomId,
        channel_id: RoomChannelId,
        target_operation_id: RoomOperationId,
    },
    /// A slash command names a bot that is no current member of the Space, its text does not
    /// start with `/<name>`, or its invocation is malformed (docs/design/bot-accounts.md).
    #[error("the bot command is invalid")]
    InvalidBotCommand,
    /// A press, choice or Yapp call names no bot's message, component or app this device can
    /// send it for, or a bot's answer is of the wrong kind (docs/design/bot-accounts.md).
    #[error("the bot interaction is invalid")]
    InvalidBotInteraction,
    /// A Yapp's host call goes only to a deployer that is a bot.
    #[error("the app's deployer is not a bot")]
    YappHostNotABot,
    /// A bot call refused on this device with a code of the closed set.
    #[error("the bot call was refused: {}", .0.name())]
    BotCall(hub_core::bot_interaction::BotReplyError),
    /// A bot answers a call that no longer waits: answered, timed out or unknown.
    #[error("the bot interaction is no longer waiting")]
    BotInteractionGone,
    /// Embeds and components are a bot's: the local account does not declare itself
    /// automated.
    #[error("only an automated account sends embeds and components")]
    NotABot,
    /// A bot message's embeds or components are refused by their bounds.
    #[error("the bot message's embeds or components are invalid")]
    InvalidBotMessage,
    /// ADR 0055 plan slice S42c: a reaction's, pin's or unpin's own refusal
    /// for a `message_id` naming no message the local account's history of
    /// `channel_id` shows here -- the message-id counterpart of
    /// [`Self::MessageNotFound`], for a use case a reader names a message to
    /// by the id every message view carries.
    #[error("room {room_id:?} channel {channel_id:?} shows no message {message_id:?}")]
    MessageIdNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// ADR 0055 plan slice S42c: [`ScopedRoomUseCases::unpin_message`]'s own refusal when
    /// no pin of the message is live here -- nothing to unpin.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} is not pinned")]
    MessageNotPinned {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// ADR 0055 plan slice S42c: [`ScopedRoomUseCases::set_reaction`]'s own
    /// refusal for a message this device lists but holds back until a
    /// denial's channel record arrives (its content reads as
    /// `ScopedMessageContent::ContentPending`): a reaction to it would wait
    /// with it.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} is held back")]
    MessageHeldBack {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// ADR 0055 plan slice S42c: [`ScopedRoomUseCases::set_reaction`]'s own
    /// refusal to withdraw a reaction the local account never made: no
    /// reaction of it with that emoji to the message is known here, so
    /// there is no operation to name and nothing to change.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} has no such reaction")]
    ReactionNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: a definition or tally this device does not hold of the message.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} has no poll")]
    PollNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: the vote or end names a poll whose scheduled or early end has
    /// passed.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} poll is closed")]
    PollClosed {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: the author already ended this poll (or its scheduled end has
    /// passed), so it cannot be ended again.
    #[error("room {room_id:?} channel {channel_id:?} message {message_id:?} poll already ended")]
    PollAlreadyEnded {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: only the message's author may end its poll early.
    #[error(
        "room {room_id:?} channel {channel_id:?} message {message_id:?} poll is not this account's"
    )]
    PollNotAuthor {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: the choice set names an option the poll does not have, or sets
    /// more than one bit on a single-choice poll.
    #[error(
        "room {room_id:?} channel {channel_id:?} message {message_id:?} poll choices are invalid"
    )]
    PollChoices {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
    },
    /// Polls: a voters request names an option past the poll's options.
    #[error(
        "room {room_id:?} channel {channel_id:?} message {message_id:?} poll has no option {option}"
    )]
    PollOptionOutOfRange {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        option: usize,
    },
    /// Polls: a marked fallback message is not editable; its definition is
    /// immutable and its text is wire content.
    #[error("room {room_id:?} channel {channel_id:?} operation {operation_id:?} is a poll message")]
    PollMessageNotEditable {
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    },
    /// Polls: a poll body failed its own shape check.
    #[error(transparent)]
    Poll(#[from] hub_core::direct_message::DirectMessagePollError),
    /// ADR 0055 plan slice S41c, decision 71: `channel_id` is deleted
    /// here, so nothing is written to it or read of its content any more
    /// (`channel_settings::require_live_channel`).
    #[error("room {room_id:?} channel {channel_id:?} is deleted")]
    ChannelArchived {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// ADR 0055 plan slice S41c, decision 72: the Space is deleted
    /// here, so nothing is written to it or read of its channels any more,
    /// beside leaving it (`channel_settings::require_live_space`).
    #[error("room {room_id:?} is deleted")]
    SpaceArchived { room_id: RoomId },
    /// Review of never-brick SP-3: the Space holds a critical governance
    /// record this build cannot apply, by a `MANAGE_SPACE` holder
    /// (`hub_room::GovernanceState::keys_need_update`), so it signs no key
    /// rotation or access grant there until updated. Everything else goes on.
    #[error("room {room_id:?} needs an update of this app to keep managing its keys")]
    KeysNeedUpdate { room_id: RoomId },
    /// P-SPACE-AUTHZ decision D5: a role, Admin or denial change whose loss
    /// batch -- the revocation with its record in every channel waiting on
    /// it -- would pass `limit` operations
    /// (`denial::MAX_LOSS_BATCH_OPERATIONS`). Refused before anything is
    /// committed; such a change becomes one record with the anchored
    /// authorization of P-SPACE-AUTHZ.
    #[error("room {room_id:?}: the change needs a loss batch of more than {limit} operations")]
    LossBatchTooLarge { room_id: RoomId, limit: usize },
    /// ADR 0055 plan slice S37c: the local account's view, which the Space
    /// directory is read from, could not be read or folded
    /// (`space_directory::ScopedRoomUseCases::space_directory`).
    #[error("the local account's Space directory could not be read")]
    SpaceDirectoryUnavailable,
    /// ADR 0055 plan slice S37d: a fault reading or recording how this
    /// device came to hold a Space
    /// ([`hub_store::Store::room_scoped_room_origin`]).
    #[error(transparent)]
    RoomOrigin(#[from] hub_store::RoomScopedRoomOriginError),
    /// 0.0.1 test #185: a fault recording a leave this device waits to sign
    /// (`pending_leave`).
    #[error(transparent)]
    PendingLeave(#[from] hub_store::RoomScopedPendingLeaveError),
    /// ADR 0055 plan slice S41c: a channel update's or a Space rename's name
    /// or topic the carrier's own shape rules refuse -- padded, holding a
    /// control character, or an update naming neither
    /// (`hub_core::room_scoped_control::RoomChannelUpdatedAction::validate_shape`)
    /// -- checked before anything is signed.
    #[error(transparent)]
    ControlShape(#[from] hub_core::room_scoped_control::RoomScopedControlShapeError),
    /// #214: a channel chat names no live voice or app channel and live text
    /// channel of the Space, so there is nothing to pair.
    #[error("a channel chat must pair a live voice or app channel with a live text channel")]
    InvalidChannelChatTarget,
    /// ADR 0055 plan slice S42c: a reaction's emoji is not one grapheme
    /// cluster free of whitespace and control characters
    /// (`hub_core::channel_reaction::validate_reaction_emoji`).
    #[error(transparent)]
    Reaction(#[from] hub_core::channel_reaction::ChannelReactionError),
    /// ADR 0055 plan slice S23b2:
    /// [`attachment_export::ScopedRoomUseCases::export_scoped_attachment`]'s
    /// own typed refusal for an `origin_operation_id` this device's local
    /// state resolves no admitted `ATTACHMENT` origin for in `channel_id`
    /// -- caught from local state before anything is decrypted, the same
    /// "a caller can only ever have this id by already having observed it
    /// locally" shape [`Self::MessageNotFound`] already documents.
    #[error(
        "room {room_id:?} channel {channel_id:?} has no locally admitted attachment origin {origin_operation_id:?}"
    )]
    AttachmentOriginNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    },
    /// ADR 0055 plan slice S23b2:
    /// [`attachment_export::ScopedRoomUseCases::export_scoped_attachment`]'s
    /// own typed refusal for a destination path with no parent directory to
    /// stage a hidden temporary file alongside (see that module's own
    /// "Staging shape" doc).
    #[error("attachment export destination has no parent directory: {destination:?}")]
    AttachmentExportDestinationInvalid { destination: std::path::PathBuf },
    /// Plan slice T4:
    /// [`attachment_export::ScopedRoomUseCases::preview_scoped_attachment`]'s
    /// own typed refusal for an attachment whose plaintext is longer than the
    /// `max_bytes` its caller allows in memory. Nothing is returned, not even
    /// a prefix of the file.
    #[error(
        "attachment origin {origin_operation_id:?} holds more than the {max_bytes} bytes a preview may return"
    )]
    AttachmentPreviewTooLarge {
        origin_operation_id: RoomOperationId,
        max_bytes: u64,
    },
    #[error(transparent)]
    Publication(#[from] hub_core::channel_publication::ChannelPublicationError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    Admission(#[from] hub_store::RoomScopedAdmissionError),
    /// FE-02: this device's unsent-message rows could not be read.
    #[error(transparent)]
    PendingSend(#[from] hub_store::PendingSendError),
    /// FE-02: the send request committed already, as a message other than
    /// the one this send names.
    #[error("the send request committed already as another message")]
    SendRequestMismatch,
    /// A GIF reference failed the GIPHY media grammar, so nothing was signed.
    #[error("the GIF reference is not a valid GIPHY media reference")]
    InvalidGif,
    /// A sticker marker or its attachment does not satisfy the sticker rules.
    #[error("the sticker does not satisfy the sticker rules")]
    InvalidSticker,
    /// A link preview no longer fits the text as authored (#220 rewrote it): its thumbnail
    /// message is not sent, and the caller sends the text without it.
    #[error("the link preview no longer fits the message")]
    LinkPreviewDropped,
    /// A sticker's canonical bytes are over the 512 KiB bound.
    #[error("the sticker is over its size bound")]
    StickerTooLarge,
    /// The local account holds no `MANAGE_EXPRESSIONS` in the Space whose
    /// hidden expressions channel it tried to write.
    #[error("room {room_id:?} account {account_id:?} lacks manage_expressions")]
    ExpressionsPermission {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// The Space has no expressions channel yet and this device may not
    /// create one.
    #[error("room {room_id:?} has not enabled stickers")]
    ExpressionsNotEnabled { room_id: RoomId },
    /// The Space's sticker pack already lists the maximum number of items.
    #[error("the Space sticker pack is full ({max} items)")]
    ExpressionsFull { max: usize },
    /// A Space pack item could not be read or verified on this device.
    #[error("the Space sticker pack item is unavailable")]
    ExpressionsUnavailable,
    #[error(transparent)]
    Durable(#[from] hub_store::RoomScopedDurableStoreError),
    /// ADR 0055 plan slice S7a: a fault from the local, per-device
    /// read-marker table itself ([`hub_store::Store::room_scoped_read_marker`]/
    /// [`hub_store::Store::advance_room_scoped_read_marker`]). See
    /// `read_marker::ScopedReadMarkerError`, this module's own use-case
    /// layer on top of that table, for the typed refusal a caller actually
    /// sees when marking a message the local store does not hold.
    #[error(transparent)]
    ReadMarker(#[from] hub_store::RoomScopedReadMarkerError),
    /// ADR 0055 plan slice M07e1: a fault from the local, per-device delivery
    /// watermark table ([`hub_store::Store::room_scoped_delivery_watermarks`]/
    /// [`hub_store::Store::raise_room_scoped_delivery_watermarks`]).
    #[error(transparent)]
    Delivery(#[from] hub_store::RoomScopedDeliveryError),
    /// P-PRESENCE-SCALE section 3: the member profile tables
    /// ([`hub_store::Store::room_scoped_member_cards`]).
    #[error(transparent)]
    MemberProfile(#[from] hub_store::RoomScopedMemberProfileError),
    #[error(transparent)]
    KeyBundle(#[from] hub_store::RoomScopedKeyBundleError),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    RoomAccountAuthority(#[from] hub_room::RoomAccountAuthorityError),
    /// ADR 0055 plan slice S46d: an operation this device authored did not
    /// verify under its own account's authority, which the proof the store
    /// commits needs.
    #[error(transparent)]
    Signature(#[from] hub_room::ScopedSupportSignatureError),
    /// ADR 0055 plan slice S46m: the room's governance has no header to
    /// give a record this device is about to sign -- it names a record this
    /// device does not hold, or its subjects do not derive.
    #[error(transparent)]
    GovernanceDraft(#[from] hub_room::GovernanceDraftError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    ChannelObjectCrypto(#[from] hub_crypto::channel_object::ChannelObjectCryptoError),
    /// The attachment's file changed between the plaintext hash pass and the
    /// encrypt pass, so the manifest would not match the bytes and no reader
    /// could open it. The upload is refused before anything is sent.
    #[error("an attachment changed between hashing and encryption")]
    AttachmentSourceChanged,
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Frontier(#[from] hub_core::room_scope_frontier::RoomScopeFrontierError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    /// ADR 0055 plan slice S23b2: a fault importing, pinning or reading an
    /// attachment's ciphertext blob
    /// ([`attachment_authoring::ScopedRoomUseCases::stage_attachments`]/
    /// [`attachment_export::ScopedRoomUseCases::export_scoped_attachment`]).
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    /// ADR 0055 plan slice S23b2: a fault recording or reading a scoped
    /// attachment's durable custody row
    /// (`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`).
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
    /// ADR 0055 plan slice S23c1: a fault reserving a scoped attachment
    /// permit (`hub_net::ScopedAttachmentPermitBook::reserve`) other than a
    /// duplicate or an exhausted quota, which are answered on the wire (see
    /// [`attachment_permit::ScopedRoomUseCases::grant_scoped_attachment_permit`]'s
    /// own doc).
    #[error(transparent)]
    AttachmentPermit(#[from] hub_net::ScopedAttachmentPermitError),
    /// ADR 0055 plan slice S23b2: a fault opening a local source file for
    /// authoring, or staging a local export destination.
    #[error(transparent)]
    ContentStaging(#[from] hub_store::ContentStagingError),
    /// ADR 0055 plan slice S23b2: local filesystem I/O outside the crypto
    /// and staging layers' own typed errors (reading a source file's
    /// metadata, creating a staging temp file).
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// ADR 0055 plan slice S23b2: an attachment's off-executor encrypt/hash
    /// blocking task ([`content_finalize::supervisor::BlockingContentTask`])
    /// panicked or was cancelled rather than returning normally.
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),
    /// ADR 0055 plan slice S23b2:
    /// [`attachment_authoring::ScopedRoomUseCases::stage_attachments`]'s
    /// own refusal for more than
    /// [`hub_core::channel_message_payload::CHANNEL_MESSAGE_ATTACHMENT_REFS`]
    /// attachments in one message, checked before any file is even opened.
    #[error("at most {max} attachments are allowed per message, {actual} were given")]
    TooManyAttachments { max: usize, actual: usize },
    /// ADR 0055 plan slice S23b2:
    /// [`attachment_authoring::ScopedRoomUseCases::stage_attachments`]'s
    /// own refusal for an attachment file that is empty or exceeds
    /// [`attachment_authoring::SCOPED_ATTACHMENT_MAX_FILE_BYTES`], checked
    /// from the file's own metadata before any encryption work begins.
    #[error("attachment file size {actual} is empty or exceeds the container's bound of {max}")]
    AttachmentFileSizeInvalid { max: u64, actual: u64 },
    /// ADR 0055 plan slice S23d:
    /// [`attachment_authoring::ScopedRoomUseCases::commit_staged_attachments`]'s
    /// own refusal when the local account's writer lane -- the membership
    /// incarnation it writes under, ADR 0055 plan slice S34b -- or the
    /// channel's current epoch changed after
    /// [`attachment_authoring::ScopedRoomUseCases::stage_attachments`] ran:
    /// every staged identity names the old writer scope and every staged
    /// ciphertext is encrypted under the old epoch, so nothing staged can be
    /// published any more. Checked under the room lock before anything is
    /// signed; the staged ciphertexts stay pinned and owned (see
    /// `attachment_authoring`'s own "Order and failure" doc). Stage the
    /// attachments again to send them.
    #[error(
        "room {room_id:?} channel {channel_id:?} writer lane or key epoch changed after its attachments were staged"
    )]
    StagedAttachmentsStale {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// ADR 0055 plan slice S24b, decision 22:
    /// [`space_avatar::ScopedRoomUseCases::set_space_avatar`]'s own image
    /// validation failure (`hub_net::validate_room_avatar`) -- format, size,
    /// dimensions or trailing-data violations, checked before any blob work.
    #[error(transparent)]
    SpaceAvatarImage(#[from] hub_net::RoomAvatarValidationError),
    /// ADR 0055 plan slice S24b, decision 22: a fault encrypting or
    /// opening a Space avatar's ciphertext
    /// ([`hub_crypto::encrypt_space_avatar`]/[`hub_crypto::open_space_avatar`]).
    #[error(transparent)]
    SpaceAvatarCrypto(#[from] hub_crypto::SpaceAvatarCryptoError),
    /// ADR 0055 plan slice S24b, decision 22:
    /// [`space_avatar::ScopedRoomUseCases::space_avatar_image`]'s own typed
    /// refusal when `room_id`'s Space has a current avatar but this device
    /// has not fetched its ciphertext yet -- the avatar counterpart of
    /// [`ScopedAttachmentState::NotDownloaded`]. Fetch it first with
    /// `crate::AccountAttachmentFetcher::fetch_scoped_space_avatar`.
    #[error("room {room_id:?} space avatar ciphertext has not been downloaded to this device")]
    SpaceAvatarNotDownloaded { room_id: RoomId },
    /// 2026-11-29 covers: a channel cover or the Space banner is set but
    /// this device has not fetched its ciphertext yet; fetch it first.
    #[error("room {room_id:?} cover ciphertext has not been downloaded to this device")]
    CoverNotDownloaded { room_id: RoomId },
    /// 2026-11-29 covers: a focal-point-only change names a subject with no
    /// cover to keep.
    #[error("room {room_id:?} has no cover to keep")]
    NoCover { room_id: RoomId },
    /// 2026-11-30 review: an opened avatar or cover decodes, but not as the
    /// image its signed record names (another format or size); it is not
    /// shown.
    #[error("room {room_id:?} image is not the one its record names")]
    ImageMismatch { room_id: RoomId },
    /// Soundboard: [`ScopedRoomUseCases::add_space_sound`]'s refusal when
    /// the Space's pack already holds `max` live sounds
    /// ([`hub_core::limits::SPACE_SOUND_PACK_MAX`]), checked before any blob
    /// work.
    #[error("the Space sound pack is full ({max} sounds)")]
    SoundPackFull { max: usize },
    /// Soundboard: `sound_id` names no live sound of `room_id`'s pack.
    #[error("room {room_id:?} has no live sound {sound_id:?}")]
    SoundNotFound {
        room_id: RoomId,
        sound_id: RoomOperationId,
    },
    /// Soundboard: the audio path refused a clip -- a source over its bound
    /// or one it cannot decode, a duration out of bounds, an encoded clip
    /// over its bound, or a fetched clip that does not decode.
    #[error(transparent)]
    SoundClip(#[from] hub_audio::SoundClipError),
    /// Test round 1, T34: the Space's word filter blocks the text about to
    /// be sent, by the entries named; an honest client refuses to send it
    /// (`word_filter`'s module doc). Checked before anything is signed.
    #[error("room {room_id:?} word filter blocks this text: {entries:?}")]
    WordFilterBlocked {
        room_id: RoomId,
        entries: Vec<String>,
    },
    /// Test round 1, T34: [`ScopedRoomUseCases::set_word_filter`]'s refusal
    /// of more entries than a word filter holds.
    #[error("word filter of {actual} entries exceeds the bound of {max}")]
    WordFilterEntriesExceeded { max: usize, actual: usize },
    /// A prune cannot represent all pins it was asked to keep.
    #[error("channel {channel_id:?} has {actual} pinned messages to keep, exceeding {max}")]
    PrunePinsExceeded {
        channel_id: RoomChannelId,
        max: usize,
        actual: usize,
    },
    /// Test round 1, T34: [`ScopedRoomUseCases::approve_message`]'s refusal
    /// when `revision_operation_id` is not the current revision of a message
    /// of `channel_id` the word filter holds here now: edited, deleted,
    /// approved or gone meanwhile, or never held.
    #[error(
        "room {room_id:?} channel {channel_id:?} holds no revision {revision_operation_id:?} for review"
    )]
    HeldMessageNotFound {
        room_id: RoomId,
        channel_id: RoomChannelId,
        revision_operation_id: RoomOperationId,
    },
    /// P-MODERATION-SCALE sections 4 to 6: an honest client refuses a
    /// message the rate limit, slow mode or the new-member wait would leave
    /// without effect (`pacing`); the local account may send there again at
    /// `retry_at_ms`. Checked before anything is signed.
    #[error(
        "room {room_id:?} channel {channel_id:?} takes this account's next message at {retry_at_ms} ({pace:?})"
    )]
    SendPaced {
        room_id: RoomId,
        channel_id: RoomChannelId,
        pace: ScopedSendPace,
        retry_at_ms: u64,
    },
    /// Moderation pack: the Space is in lockdown and admits nobody new;
    /// every invite, join link and approval refuses before anything is
    /// signed.
    #[error("room {room_id:?} is not accepting new members right now")]
    SpaceLockedDown { room_id: RoomId },
    /// Moderation pack: the local account is in timeout in the Space until
    /// `until_ms`, and may not react, vote, speak or write to apps.
    #[error("the local account is in timeout in room {room_id:?} until {until_ms}")]
    TimedOut { room_id: RoomId, until_ms: u64 },
    /// 6e E3: an honest client refuses what newcomer probation forbids
    /// (`probation`) until `until_ms`. Checked before anything is signed.
    #[error("room {room_id:?} holds this newcomer's {restriction:?} until {until_ms}")]
    NewcomerProbation {
        room_id: RoomId,
        restriction: ScopedNewcomerRestriction,
        until_ms: u64,
    },
}

/// Scoped-room use cases (ADR 0055 plan slice S6). Construct through
/// [`HubApp::scoped_rooms`]; every accumulated registry this struct touches
/// (accepted authorities, the pending-import buffer) lives on `HubApp`
/// itself, so a fresh `ScopedRoomUseCases` value always sees the same
/// process-wide state.
pub struct ScopedRoomUseCases {
    app: Arc<HubApp>,
    // Set only on the private, short-lived value used by one catch-up admission.
    admission_peer_authorities: Vec<Arc<AcceptedRoomAccountAuthority>>,
    // Set with it: that admission refuses what it was handed and cannot settle at once.
    catch_up: bool,
}

/// SEC-1: the owed channel rotation a loss batch records in its own write.
struct OwedRotation {
    /// The line whose rotation the batch skipped.
    line: RoomChannelId,
    /// When the room's watcher should pay it.
    due_at_ms: u64,
}

impl ScopedRoomUseCases {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self {
            app,
            admission_peer_authorities: Vec::new(),
            catch_up: false,
        }
    }

    /// The member cap: checked here, where a member is added, and nowhere else.
    pub(super) fn require_member_capacity(
        &self,
        state: &hub_room::GovernanceState,
    ) -> Result<(), ScopedRoomError> {
        let cap = if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
            hub_core::limits::MAX_GROUP_MEMBERS
        } else {
            self.app.scoped_room_runtime.local_member_cap()
        };
        if state.member_count() >= cap {
            return Err(ScopedRoomError::Rejected(ScopedRejectReason::SpaceFull));
        }
        Ok(())
    }

    pub(super) fn require_new_member_capacity(
        &self,
        state: &hub_room::GovernanceState,
        account: AccountId,
    ) -> Result<(), ScopedRoomError> {
        if state.is_member(account) {
            return Ok(());
        }
        self.require_member_capacity(state)
    }

    #[cfg(test)]
    pub(super) fn set_member_cap_for_test(&self, cap: usize) {
        self.app.scoped_room_runtime.set_local_member_cap(cap);
    }

    /// Creates a brand-new Space: `SPACE_CREATED` as this device's first
    /// operation in the Space's own governance scope, with a fresh
    /// entropy-drawn nonce so no other account can claim the derived room
    /// id (G1/decision 13). Default member permissions are view plus
    /// send (G5); the owner itself holds every assignable bit
    /// (`GovernanceState::permission_of`), not a mask stored here.
    pub fn create_space(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        now_ms: u64,
    ) -> Result<ScopedSpaceCreated, ScopedRoomError> {
        self.create_space_with_policy(device, name, RoomScopedJoinPolicy::INVITE_ONLY, now_ms)
    }

    /// The first durable state includes the chosen policy. Invite-only is the
    /// genesis rule. Other modes use the existing signed policy action in the
    /// same admission batch, before any reader or channel sees the Space.
    pub fn create_space_with_policy(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        policy: RoomScopedJoinPolicy,
        now_ms: u64,
    ) -> Result<ScopedSpaceCreated, ScopedRoomError> {
        let mut entropy = OsEntropy;
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let account_id = identity.account_id();

        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let genesis = RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            space_kind: hub_core::room_scoped_control::SpaceKind::SPACE,
            group_channels: None,
            creator_account_id: account_id,
            creator_device_id: device.device_id(),
            creator_device_generation: device.generation(),
            nonce,
        };
        let room_id = derive_room_scoped_room_id(&genesis)?;
        let _slot = self.app.reserve_space_action(room_id)?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;

        let action = RoomSpaceCreatedAction {
            version: WireVersion::new(),
            kind: RoomSpaceCreatedKind::GENESIS,
            genesis,
            name: RoomName::new(name.to_string())?,
            default_member_permissions: authoring::DEFAULT_MEMBER_PERMISSIONS,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_created(&action)?;
        // The Space's first record: an empty store gives it `author_seq` 1
        // and no parents.
        let scope = authoring::space_scope(room_id);
        let signed = governance::sign(
            &self.app,
            device,
            scope,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;
        let mut batch = vec![signed];
        if policy != RoomScopedJoinPolicy::INVITE_ONLY {
            let control =
                RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
                    version: WireVersion::new(),
                    policy,
                    ext: Default::default(),
                })?;
            let signed = governance::sign(
                &self.app,
                device,
                authoring::space_scope(room_id),
                &local_authority,
                &control,
                &batch,
                now_ms,
            )?;
            batch.push(signed);
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: a brand-new Space belongs on the local
        // account's own Space list and is itself now a valid detail-query
        // target, so both scopes wake the desktop's query layer; nothing
        // else could possibly already be showing this room.
        self.commit_operations(
            room_id,
            batch,
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        )?;
        // ADR 0055 plan slices S37c and S37d: the session runtime records the
        // membership in the account's Space directory.
        self.app.scoped_room_runtime.membership_changes().publish();
        // ADR 0055 plan slice S37d: created here, so nothing in it was ever
        // unread before this device held it. Best-effort, like the record of
        // an admitted membership (`space_directory`).
        let origin = hub_store::RoomScopedRoomOriginRecord {
            origin: hub_store::RoomScopedRoomOrigin::Created,
            first_admitted_ms: now_ms.max(1),
        };
        if let Err(error) = self
            .app
            .store()
            .record_room_scoped_room_origin(room_id, origin)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped rooms: recording a Space's origin failed"
            );
        }

        Ok(ScopedSpaceCreated {
            room_id,
            genesis_operation_id: operation_id,
        })
    }

    /// Creates an open channel: [`Self::create_channel_with_access`] with a
    /// read-write grant to everyone, so every current and future member
    /// reads and writes it (ADR 0055 plan slice S34d, decision 32).
    pub fn create_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        self.create_channel_with_access(
            device,
            room_id,
            name,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            now_ms,
        )
    }

    /// Creates a channel named `name` whose access list is the creator's
    /// own read-write grant plus `access` (ADR 0055 plan slice S34d, owner
    /// decisions 20 and 32), in one atomic batch: `CHANNEL_CREATED`; the
    /// creator's `CHANNEL_ACCESS_GRANTED` to its own current membership
    /// incarnation, as its next operation there, which is how a
    /// `manage_channels` holder outside the owner and Admin class founds a
    /// channel it reads; one `CHANNEL_ACCESS_GRANTED` per entry of `access`,
    /// in order; its `CHANNEL_PLACEMENT_SET` at the end of the uncategorised
    /// channels (`authoring::next_channel_placements`), so the Space lists
    /// channels in the order they were made; and the channel's first key
    /// epoch (`CHANNEL_KEY_EPOCH`,
    /// reason `INITIAL`, [`Self::author_channel_epoch`]) sealed to every
    /// current member those grants, the owner and the Admin class give
    /// access, whose key this device keeps for its own next write. When the
    /// last uncategorised channel's key has no room left after it, the batch
    /// also re-places a run of the uncategorised channels this account
    /// reads, respaced with the new one; when channels it does not read
    /// close the bucket, the new channel lands just before them. Either way
    /// creating never runs out of keys.
    ///
    /// The channel is open iff `access` holds a grant to everyone
    /// ([`Self::create_channel`]), private otherwise: then only the owner,
    /// the Admin class, the creator and the members and role holders
    /// `access` names read it, and no other member learns it exists. A grant
    /// to everyone read-only beside a role's read-write one makes an
    /// announcement channel (decision 34).
    ///
    /// Refused before anything is signed, as a typed [`ScopedRoomError`]: a
    /// device whose account is no member ([`ScopedRoomError::NotSpaceMember`]);
    /// a deleted Space ([`ScopedRoomError::SpaceArchived`], ADR 0055 plan
    /// slice S41c); an account without `manage_channels` ([`ScopedRoomError::Rejected`]
    /// with `ChannelCreatePermissionDenied`); a member grantee not naming its
    /// subject's current membership incarnation
    /// ([`ScopedRoomError::NotSpaceMember`] naming the subject); a role
    /// grantee that does not stand ([`ScopedRoomError::RoleNotFound`]); and a
    /// grantee named twice, the creator's own grant included
    /// ([`ScopedRoomError::Rejected`] with `ChannelAccessAlreadyGranted`).
    pub fn create_channel_with_access(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        let text = RoomChannelType::TEXT;
        self.create_channel_of_type(device, room_id, name, text, None, access, now_ms)
    }

    /// Creates a voice channel (plan milestone M12, ADR 0055 decision
    /// 43): exactly [`Self::create_channel_with_access`]'s batch, open or
    /// private by the same rule, for a channel whose type is voice for good.
    /// Its readers take part in it by their voice standing
    /// ([`hub_room::GovernanceState::voice_standing`], see
    /// [`Self::join_voice`]), and it carries no messages, edits, attachments
    /// or tombstones, which the content use cases refuse before signing
    /// ([`ScopedRoomError::Rejected`] with `VoiceChannelContent`).
    pub fn create_voice_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        let voice = RoomChannelType::VOICE;
        self.create_channel_of_type(device, room_id, name, voice, None, access, now_ms)
    }

    /// The batch behind [`Self::create_channel_with_access`] and
    /// [`Self::create_voice_channel`], for a channel of `channel_type` shown
    /// with `icon`, the id of an icon of the app's built-in set (test round
    /// 1, T10), where those two create a channel with none. An icon that is
    /// no kebab-case ASCII id within its bound is refused before anything is
    /// signed ([`ScopedRoomError::ControlShape`]).
    #[allow(clippy::too_many_arguments)]
    pub fn create_channel_of_type(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        channel_type: RoomChannelType,
        icon: Option<&str>,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        self.create_channel_inner(
            device,
            room_id,
            name,
            channel_type,
            icon,
            access,
            now_ms,
            false,
        )
    }

    /// Creates the Space's hidden expressions channel, once: a normal open
    /// text channel marked by the even `CHANNEL_CREATED` extension field 2,
    /// so an older client sees an ordinary channel while a new one keeps it
    /// out of lists, unread counts, search and notifications. Needs
    /// `MANAGE_CHANNELS`, like any channel creation; returns the id of the
    /// Space's one expressions channel when one exists already.
    pub fn create_expressions_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        if let Some(channel_id) = self
            .expressions_channel(room_id)
            .map_err(|_| ScopedRoomError::ExpressionsUnavailable)?
        {
            return Ok(channel_id);
        }
        self.create_channel_inner(
            device,
            room_id,
            "Expressions",
            RoomChannelType::TEXT,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            now_ms,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_channel_inner(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        channel_type: RoomChannelType,
        icon: Option<&str>,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        now_ms: u64,
        expressions: bool,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        let icon = icon
            .map(|icon| RoomIconId::new(icon.to_owned()))
            .transpose()?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Global)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&space_state, room_id, account_id)?;
        channel_settings::require_live_space(&space_state)?;
        let manages_channels = space_state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        if !manages_channels {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ChannelCreatePermissionDenied,
            ));
        }
        // Hostile audit review of land/c2 (B1.3): a creation that would have no effect is
        // refused here, never accepted and then silently ineffective. Past the signed-time
        // rate it waits; a bucket about to fill is first left by a record of this device's own
        // Space chain, in the same batch, unless this account owns the Space. The room's lock,
        // held from above until the batch commits, serializes this device's creations, so two
        // at once never both read a bucket at N-1.
        let standing =
            governance::own_creation_standing(&self.app, room_id, account_id, device, now_ms)?;
        // A modified client (swarm only) skips both: its flood is the receivers' to judge.
        #[cfg(feature = "swarm-hooks")]
        let standing = if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_CREATION_LIMITS) {
            hub_room::OwnCreationStanding {
                rate_reached: false,
                bucket_creations: 0,
                bucket_opens: false,
                ..standing
            }
        } else {
            standing
        };
        if standing.rate_reached {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ChannelCreationRate,
            ));
        }
        // GOV-05: a new bucket opens only over a record of another account the device's own
        // newest Space record had not seen; with none, a full bucket waits like the rate.
        let bucketed = space_state.owner_account_id() != Some(account_id);
        let open_bucket = bucketed
            && standing.bucket_opens
            && standing.bucket_creations + 1 >= hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
        if bucketed
            && !open_bucket
            && standing.bucket_creations >= hub_core::limits::ROOM_CHANNEL_CREATION_BURST
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ChannelCreationRate,
            ));
        }
        // The rule refuses a creation dated before the newest record of its device's own Space
        // chain its anchor holds. A clock behind that record by no more than the skew dates the
        // creation at it; one further behind is refused here, before anything is signed, rather
        // than dated far ahead of now or signed into a refusal (re-review).
        let newest = standing.newest_space_signed_ms.unwrap_or(0);
        if newest > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ClockBeforeParent,
            ));
        }
        let now_ms = now_ms.max(newest);
        let membership =
            space_state
                .membership(account_id)
                .ok_or(ScopedRoomError::NotSpaceMember {
                    room_id,
                    account_id,
                })?;
        let founding = RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id: membership,
        };
        // ADR 0055 plan slice S35: every founding grant reads under the
        // Space's history policy, which a channel with no history yet shows
        // in full either way.
        let history = space_state.history_policy();
        let mut grants = vec![(founding, RoomChannelAccessMode::READ_WRITE)];
        for (grantee, mode) in access {
            require_grantee(&space_state, room_id, *grantee)?;
            if grants.iter().any(|(granted, _)| granted == grantee) {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::ChannelAccessAlreadyGranted,
                ));
            }
            grants.push((*grantee, *mode));
        }

        let mut entropy = OsEntropy;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let channel_body = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id,
            nonce,
        };
        let channel_id = derive_room_channel_id(&channel_body)?;

        let ext = hub_core::room_scoped_control::RoomChannelCreatedExt {
            expressions: expressions.then_some(()),
            ..Default::default()
        };
        let action = RoomChannelCreatedAction {
            version: WireVersion::new(),
            kind: RoomChannelCreatedKind::GENESIS,
            channel_type,
            channel: channel_body,
            name: RoomChannelName::new(name.to_string())?,
            icon,
            ext,
        };
        let control = RoomScopedControlAction::channel_created(&action)?;
        let mut batch = Vec::new();
        if open_bucket {
            let opened = RoomScopedControlAction::creation_bucket_opened(
                &hub_core::room_scoped_control::RoomCreationBucketOpenedAction {
                    version: WireVersion::new(),
                    ext: Default::default(),
                },
            )?;
            batch.push(governance::sign(
                &self.app,
                device,
                authoring::space_scope(room_id),
                &local_authority,
                &opened,
                &batch,
                now_ms,
            )?);
        }
        // The channel's founding operation, the first record of its scope,
        // carries no channel proof yet (`governance::sign`); its anchor holds
        // the bucket record above.
        let channel = authoring::channel_scope(room_id, channel_id);
        let creation = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &batch,
            now_ms,
        )?;

        // Each grant follows the one before it in this device's chain, the
        // creator's own first, right after the creation.
        batch.push(creation);
        for (grantee, mode) in grants {
            let control = access_granted_control(grantee, mode, history)?;
            let grant = governance::sign(
                &self.app,
                device,
                channel,
                &local_authority,
                &control,
                &batch,
                now_ms,
            )?;
            batch.push(grant);
        }
        // Test round 1, backlog item D: the channel lands at the end of the
        // uncategorised bucket, so channels list in the order they were
        // created and every move finds a key between two of them.
        let (order_key, respaced) =
            authoring::next_channel_placements(&space_state, room_id, account_id)?;
        let placement = RoomChannelPlacementSetAction {
            version: WireVersion::new(),
            category_id: None,
            order_key,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_placement_set(&placement)?;
        let placed = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &batch,
            now_ms,
        )?;
        batch.push(placed);
        let state = governance::state(&self.app, room_id)?;
        let epoch = self.author_channel_epoch(
            device,
            &local_authority,
            &state,
            channel_id,
            &batch,
            now_ms,
        )?;
        batch.extend(epoch.operations);
        // ADR 0055 plan slice S18: a new channel changes this Space's own
        // channel list and is now a valid target for the channel itself.
        let mut scopes = vec![
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ];
        // A respaced sibling keeps its own stored category (an archived or
        // not yet known one still reads as uncategorised): only its key moves.
        for (sibling_id, order_key) in respaced {
            let action = RoomChannelPlacementSetAction {
                version: WireVersion::new(),
                category_id: space_state
                    .channel_placement(sibling_id)
                    .and_then(|placement| placement.category_id),
                order_key,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::channel_placement_set(&action)?;
            let signed = governance::sign(
                &self.app,
                device,
                authoring::channel_scope(room_id, sibling_id),
                &local_authority,
                &control,
                &batch,
                now_ms,
            )?;
            batch.push(signed);
            scopes.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: sibling_id,
            });
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations(room_id, batch, Vec::new(), &authorities, scopes)?;
        self.app
            .scoped_room_runtime
            .cache_channel_epoch_key(epoch.epoch_id, epoch.epoch_key);
        Ok(channel_id)
    }

    /// [`Self::grant_channel_access_with_history`] reading under the Space's
    /// history policy ([`hub_room::GovernanceState::history_policy`]).
    pub fn grant_channel_access(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
        mode: RoomChannelAccessMode,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.grant_channel_access_with_history(
            device, room_id, channel_id, grantee, mode, None, now_ms,
        )
    }

    /// Grants `grantee` -- one member's membership incarnation, every holder
    /// of a role, or every member -- `mode` access to `channel_id`
    /// (`CHANNEL_ACCESS_GRANTED`, ADR 0055 plan slices S34c and S34d, owner
    /// decision 32), with `history` as its history entitlement (plan slice
    /// S35), the Space's history policy for `None`: `ALL_RETAINED` lets the
    /// grantee read the channel's whole retained history, `FROM_GRANT` shows
    /// it only what follows the grant. In the same batch it seals, to every
    /// current device of every member that reads the channel with the grant,
    /// under the membership incarnation each writes under (plan slice
    /// S34b): every retained epoch it lacks to one the grant gives the whole
    /// history ([`gained_history_readers`], [`Self::seal_retained_epochs`]),
    /// and the current epoch to any other holding no key of it
    /// ([`epoch_rotation::unsealed_readers`]) -- the member, the role's holders
    /// or every member the grant reaches. That is how an account granted
    /// access reads what is sent from now on and, as its entitlement says,
    /// what was retained before. An epoch this device cannot open is sealed
    /// nothing -- the grant itself still succeeds, and the sweep of a device
    /// that reads the channel reseals it (`sweep`), as a `manage_channels`
    /// holder's next send does (`epoch_rotation`). An account that gains
    /// access through a role assigned after the grant is sealed its keys by
    /// the assignment's own batch (`roles`). Once committed, a grant that
    /// leaves the channel private asks this device's session runtime to
    /// introduce itself to every account it gave the channel (ADR 0055 plan
    /// slice S34f, `session_runtime::ScopedIntroductions`), without waiting on
    /// a dial.
    ///
    /// Refused before anything is signed, in the reducer's own order, as a
    /// typed [`ScopedRoomError`]: a device whose account is no member
    /// ([`ScopedRoomError::NotSpaceMember`]); a member grantee not naming
    /// its subject's current membership incarnation
    /// ([`ScopedRoomError::NotSpaceMember`] naming the subject) -- a grant
    /// under an incarnation a kick, ban or leave ended would give nothing; a
    /// role grantee that does not stand ([`ScopedRoomError::RoleNotFound`]);
    /// an account without `manage_channels` ([`ScopedRoomError::Rejected`]
    /// with `ChannelAccessGrantPermissionDenied`) or without access to the
    /// channel ([`ScopedRoomError::NoChannelAccess`]); and a grantee a live
    /// grant already names there ([`ScopedRoomError::Rejected`] with
    /// `ChannelAccessAlreadyGranted`), whatever its mode or history: either
    /// changes by revoking the grant and granting again. Returns the grant's
    /// own operation id, the one [`Self::revoke_channel_access`] names.
    #[allow(clippy::too_many_arguments)]
    pub fn grant_channel_access_with_history(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
        mode: RoomChannelAccessMode,
        history: Option<RoomHistoryEntitlement>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;

        self.grant_channel_access_with_history_locked(
            device, room_id, channel_id, grantee, mode, history, now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn grant_channel_access_with_history_locked(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
        mode: RoomChannelAccessMode,
        history: Option<RoomHistoryEntitlement>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let channel = authoring::channel_scope(room_id, channel_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_grantee(&state, room_id, grantee)?;
        require_channel_manager(
            &state,
            room_id,
            channel_id,
            account_id,
            ScopedRejectReason::ChannelAccessGrantPermissionDenied,
        )?;
        let duplicate = state
            .live_access_grants(channel_id)
            .values()
            .any(|(live, _)| *live == grantee);
        if duplicate {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ChannelAccessAlreadyGranted,
            ));
        }

        let history = history.unwrap_or_else(|| state.history_policy());
        let control = access_granted_control(grantee, mode, history)?;
        let signed = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut granted = governance::state(&self.app, room_id)?;
        let mut context = vec![signed];
        if state.is_private(channel_id) && !granted.is_private(channel_id) {
            let epoch = self.author_channel_epoch(
                device,
                &local_authority,
                &granted,
                channel_id,
                &context,
                now_ms,
            )?;
            context.extend(epoch.operations);
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch.epoch_id, epoch.epoch_key);
            granted = governance::state(&self.app, room_id)?;
        }
        // ADR 0055 plan slice S35: a reader the grant gives the whole history
        // is sealed every retained epoch it lacks, the current one included,
        // and any other reader without a key of the current epoch that one.
        let whole = gained_history_readers(&self.app, &state, &granted, channel_id)?;
        let mut epoch_grants =
            self.seal_retained_epochs(device, &local_authority, &granted, channel_id, &whole)?;
        let recipients: Vec<(AccountId, RoomOperationId)> =
            epoch_rotation::unsealed_readers_with_bundles(&self.app, &granted, channel_id)?
                .into_iter()
                .filter(|reader| !whole.contains(reader))
                .collect();
        let current =
            self.seal_current_epoch(device, &local_authority, &granted, channel_id, &recipients)?;
        epoch_grants.extend(current);
        let sealed_operations = authoring::author_keys_sealed_operations(
            &self.app,
            device,
            &local_authority,
            &granted,
            channel_id,
            &context,
            epoch_grants,
            now_ms,
        )?;

        let mut operations = context;
        operations.extend(sealed_operations);

        let introduced = gained_private_readers(&state, &granted, channel_id);

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: a channel access grant changes who can
        // read and send in this channel -- the channel list (`Space`) and
        // this channel's own scope.
        self.commit_operations(
            room_id,
            operations,
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        )?;
        // ADR 0055 plan slice S34f: whoever the grant gave the private
        // channel hears of it from this device at once.
        self.app
            .scoped_room_runtime
            .introductions()
            .request(account_id, room_id, introduced);

        Ok(operation_id)
    }

    /// Replaces a rule under one room-owner lock. Preflight the state after its removal
    /// before committing anything; ordinary explicit revocation keeps its existing semantics.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_channel_access(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grant_id: RoomOperationId,
        mode: RoomChannelAccessMode,
        history: Option<RoomHistoryEntitlement>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let author = self.local_account_authority(room_id)?;
        let account = author.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account)?;
        require_channel_manager(
            &state,
            room_id,
            channel_id,
            account,
            ScopedRejectReason::ChannelAccessGrantPermissionDenied,
        )?;
        let grants = state.live_access_grants(channel_id);
        let (grantee, _) =
            grants
                .get(&grant_id)
                .copied()
                .ok_or(ScopedRoomError::ChannelAccessGrantNotFound {
                    room_id,
                    channel_id,
                    grant_operation_id: grant_id,
                })?;
        require_grantee(&state, room_id, grantee)?;
        if grants
            .iter()
            .any(|(id, (live, _))| *id != grant_id && *live == grantee)
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ChannelAccessAlreadyGranted,
            ));
        }
        let roles = state.member_roles(account);
        let retains_access = state.owner_account_id() == Some(account)
            || state.is_admin(account)
            || grants.iter().any(|(id, (grantee, _))| {
                *id != grant_id
                    && match grantee {
                        RoomChannelAccessGrantee::Everyone => true,
                        RoomChannelAccessGrantee::Role { role_id } => roles.contains(role_id),
                        RoomChannelAccessGrantee::Member {
                            account_id,
                            membership_operation_id,
                        } => {
                            *account_id == account
                                && state.membership(account) == Some(*membership_operation_id)
                        }
                    }
            });
        if !retains_access {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: account,
            });
        }
        // Validate the complete replacement before the old grant can be revoked.
        access_granted_control(
            grantee,
            mode,
            history.unwrap_or_else(|| state.history_policy()),
        )?;
        self.revoke_channel_access_locked(device, room_id, channel_id, grant_id, now_ms)?;
        self.grant_channel_access_with_history_locked(
            device, room_id, channel_id, grantee, mode, history, now_ms,
        )
    }

    /// Revokes the live access grant `grant_operation_id` of `channel_id`
    /// (`CHANNEL_ACCESS_REVOKED`, ADR 0055 plan slices S34c and S34d, owner
    /// decisions 32 and 33), committed as a loss batch
    /// ([`Self::author_loss_batch`]): in that channel alone, a record of the
    /// loss for every subject of the grant -- the member, the role's holders
    /// or every member -- that holds a chain there, stating what this device
    /// had admitted of it, and, when the channel's current epoch reached an
    /// account that no longer reads the channel, a new epoch sealed only to
    /// its remaining readers, so nothing written there from then on is
    /// readable to the others. A subject that still reads the channel
    /// through another source keeps reading it. A device revoking the grant
    /// its own account reads the channel through leaves the rotation to
    /// another `manage_channels` holder's send path, as a leave does.
    ///
    /// Refused before anything is signed, as a typed [`ScopedRoomError`]: a
    /// device whose account is no member ([`ScopedRoomError::NotSpaceMember`]);
    /// an account without `manage_channels` ([`ScopedRoomError::Rejected`]
    /// with `ChannelAccessRevokePermissionDenied`) or without access to the
    /// channel ([`ScopedRoomError::NoChannelAccess`]); and a grant that is no
    /// live access grant of the channel here -- unknown, without effect or
    /// already revoked ([`ScopedRoomError::ChannelAccessGrantNotFound`]).
    /// Returns the revocation's own operation id.
    pub fn revoke_channel_access(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grant_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::All)?;

        self.revoke_channel_access_locked(device, room_id, channel_id, grant_operation_id, now_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn revoke_channel_access_locked(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        grant_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let channel = authoring::channel_scope(room_id, channel_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_channel_manager(
            &state,
            room_id,
            channel_id,
            account_id,
            ScopedRejectReason::ChannelAccessRevokePermissionDenied,
        )?;
        if !state
            .live_access_grants(channel_id)
            .contains_key(&grant_operation_id)
        {
            return Err(ScopedRoomError::ChannelAccessGrantNotFound {
                room_id,
                channel_id,
                grant_operation_id,
            });
        }

        // Retire the public root while its delivery lane is still public. This also
        // publishes the retirement when the last public channel becomes private.
        let mut prefix = Vec::new();
        if state
            .live_access_grants(channel_id)
            .get(&grant_operation_id)
            .is_some_and(|(grantee, _)| *grantee == RoomChannelAccessGrantee::Everyone)
            && let Some(epoch) = state
                .channel_key_epoch(channel_id)
                .filter(|e| e.audience.is_some())
        {
            let mut next = epoch.epoch_id_body;
            use hub_crypto::EntropySource;
            hub_crypto::OsEntropy.fill(&mut next.nonce)?;
            next.epoch = next.epoch.saturating_add(1);
            next.issuer_account_id = account_id;
            next.issuer_device_id = device.device_id();
            next.issuer_device_generation = device.generation();
            if let Some(root) =
                self.prepare_audience_epoch(device, &state, &next, &[], false, now_ms)?
            {
                prefix.extend(root.operations);
            }
        }
        let action = RoomChannelAccessRevokedAction {
            version: WireVersion::new(),
            grant_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_access_revoked(&action)?;
        let revocation = governance::sign(
            &self.app,
            device,
            channel,
            &local_authority,
            &control,
            &prefix,
            now_ms,
        )?;
        let operation_id = revocation.unsigned.operation_id;
        prefix.push(revocation);

        let revoked = governance::state(&self.app, room_id)?;
        let rotate = revoked.channel_access(account_id, channel_id).is_some();
        // ADR 0055 plan slice S18: a revocation changes who reads this
        // channel -- the channel list (`Space`) and this channel's own scope,
        // whose held-back content its records decide.
        self.author_loss_batch(
            device,
            local_authority,
            prefix,
            rotate,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
            now_ms,
        )?;
        Ok(operation_id)
    }

    /// The issuer's seals for a join it accepted ([`Self::seal_open_channels`]), then the debt
    /// the acceptance's commit recorded is cleared (M17). A failure to clear it only leaves a
    /// row the next drain finds paid: sealing again gives a key the joiner holds nothing.
    pub(super) fn seal_join(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        joiner: AccountId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        self.seal_open_channels(device, room_id, joiner, now_ms)?;
        if let Err(error) = self
            .app
            .store()
            .clear_room_scoped_owed_join_seals(room_id, joiner)
        {
            tracing::warn!(room = ?room_id, ?error, "scoped join: the paid seal debt stays");
        }
        Ok(())
    }

    /// L4: one page of `room_id`'s background deletion of purged and pruned content, under the
    /// room's lock, without waiting for the room's next commit.
    pub(super) fn continue_moderation_deletion(&self, room_id: RoomId) {
        let owner = match self.room_owner(room_id) {
            Ok(owner) => owner,
            Err(error) => {
                tracing::warn!(room = ?room_id, ?error, "scoped moderation: the room lock is unavailable");
                return;
            }
        };
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        purge::continue_moderation_deletion(&self.app, room_id);
    }

    /// M17/T5/S5: pays the join seals this device owes as an issuer whose acceptance committed
    /// and whose seals did not -- a crash between the two commits. A room this device no longer
    /// holds owes nothing any more. A debt the local account can no longer pay (it left the
    /// Space) or whose joiner is no longer a member is a definitive failure; a governance read or
    /// store error may pass by itself and is not. Only definitive failures count toward
    /// [`hub_store::MAX_OWED_JOIN_SEAL_FAILURES`], and every failure spaces the next try by its
    /// backoff, so a page does not retry a debt every pass. Bounded: at most
    /// [`OWED_JOIN_SEALS_PAGE`] due rows per call.
    pub(super) fn pay_owed_join_seals(&self, device: &DeviceKeyBundle, now_ms: u64) {
        // Multi-account Seeder: the seals stay owed until the account is open again.
        if self.app.serving_only() {
            return;
        }
        let store = self.app.store();
        let owed = match store.room_scoped_owed_join_seals(now_ms, OWED_JOIN_SEALS_PAGE) {
            Ok(owed) => owed,
            Err(error) => {
                tracing::warn!(?error, "scoped join: reading owed join seals failed");
                return;
            }
        };
        if owed.is_empty() {
            return;
        }
        let known = match store.room_scoped_known_rooms() {
            Ok(known) => known,
            Err(error) => {
                tracing::warn!(?error, "scoped join: reading the known rooms failed");
                return;
            }
        };
        let local = match self.local_account_id() {
            Ok(local) => local,
            Err(error) => {
                tracing::warn!(?error, "scoped join: reading the local account failed");
                return;
            }
        };
        for (room_id, joiner, _) in owed {
            let outcome = if !known.contains(&room_id) {
                match store.clear_room_scoped_owed_join_seals(room_id, joiner) {
                    Ok(()) => OwedSealOutcome::Cleared,
                    Err(error) => OwedSealOutcome::Transient(error.into()),
                }
            } else {
                match governance::state(&self.app, room_id) {
                    Ok(state) if !state.is_member(local) => OwedSealOutcome::Definitive(
                        "the local account is no longer a member of the Space",
                    ),
                    Ok(state) if !state.is_member(joiner) => {
                        OwedSealOutcome::Definitive("the joiner is no longer a member")
                    }
                    Ok(_) => match self.seal_join(device, room_id, joiner, now_ms) {
                        Ok(()) => OwedSealOutcome::Paid,
                        Err(error) => OwedSealOutcome::Transient(error),
                    },
                    Err(error) => OwedSealOutcome::Transient(error),
                }
            };
            let (definitive, error) = match outcome {
                OwedSealOutcome::Paid | OwedSealOutcome::Cleared => continue,
                OwedSealOutcome::Transient(error) => (false, Some(error.to_string())),
                OwedSealOutcome::Definitive(reason) => (true, Some(reason.to_owned())),
            };
            tracing::warn!(
                room = ?room_id,
                joiner = ?joiner,
                definitive,
                error = ?error,
                "scoped join: paying owed join seals failed"
            );
            match store
                .record_room_scoped_owed_join_seal_failure(room_id, joiner, definitive, now_ms)
            {
                Ok(true) => tracing::warn!(
                    room = ?room_id,
                    "scoped join: an unpayable seal debt was dropped after its last try"
                ),
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    ?error,
                    "scoped join: the failed seal debt could not be counted"
                ),
            }
        }
    }

    /// The join issuer's part of a join (ADR 0055 plan slices S34d and S35;
    /// see `join`'s module doc): seals, in one batch, to every current device
    /// of `joiner_account_id`, a member just admitted, under its membership
    /// incarnation, every open channel's keys this device reads that the
    /// joiner's history there gives it
    /// ([`hub_room::GovernanceState::channel_history`]): every retained
    /// epoch it lacks for the whole history ([`Self::seal_retained_epochs`]),
    /// the current epoch alone for history from its join on. An open
    /// channel's grant to everyone already gives the joiner access, so no
    /// grant is authored and `manage_channels` is not needed: sealing a key
    /// needs access alone, which is what lets an issuer holding `invite`
    /// without `manage_channels` complete a join. A private channel gives the
    /// joiner nothing, and an epoch this device cannot open, or that already
    /// reached the joiner, is sealed nothing: a `manage_channels` holder's
    /// next send there seals it (`epoch_rotation`), as the sweep of a device
    /// that can open it does (`sweep`). A deleted channel, or every channel
    /// of a deleted Space, is sealed nothing (ADR 0055 plan slice S41c):
    /// nothing is ever encrypted there again.
    fn seal_open_channels(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        joiner_account_id: AccountId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        // What one channel's seals change touches no other channel.
        let state = governance::state(&self.app, room_id)?;
        let mut operations: Vec<SignedRoomScopedOperation> = Vec::new();
        let root_granted = if let Some(membership) = state.membership(joiner_account_id)
            && let Some((channel, _)) = state.channels().find(|(id, _)| {
                state.channel_line(*id) == Some(state.space_line())
                    && !state.is_channel_archived(*id)
                    && state.channel_access(account_id, *id).is_some()
            })
            && let Some((epoch, seals)) = self.author_audience_grants(
                device,
                &local_authority,
                &state,
                channel,
                &[(joiner_account_id, membership)],
                &[],
                now_ms,
            )? {
            operations.extend(seals);
            Some(epoch)
        } else {
            None
        };
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            let readable = state.channel_access(account_id, channel_id).is_some();
            let deleted = state.is_archived() || state.is_channel_archived(channel_id);
            if state.is_private(channel_id) || !readable || deleted {
                continue;
            }
            let Some(membership) = state.channel_lane_basis(channel_id, joiner_account_id) else {
                continue;
            };
            let joiner = [(joiner_account_id, membership)];
            let whole = epoch_rotation::reads_whole_history(&state, joiner_account_id, channel_id);
            let grants = if whole {
                self.seal_retained_epochs(device, &local_authority, &state, channel_id, &joiner)?
            } else if epoch_rotation::unsealed_readers_with_bundles(&self.app, &state, channel_id)?
                .contains(&joiner[0])
            {
                self.seal_current_epoch(device, &local_authority, &state, channel_id, &joiner)?
            } else {
                continue;
            };
            let grants = grants
                .into_iter()
                .filter(|grant| {
                    state
                        .audience_binding(grant.epoch_id)
                        .is_none_or(|binding| Some(binding.epoch) != root_granted)
                })
                .collect();
            let sealed = authoring::author_keys_sealed_operations(
                &self.app,
                device,
                &local_authority,
                &state,
                channel_id,
                &operations,
                grants,
                now_ms,
            )?;
            operations.extend(sealed);
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // Like a reseal, a key sealed to a member shows nowhere by itself.
        self.commit_operations(room_id, operations, Vec::new(), &authorities, Vec::new())
    }

    /// Creates a category (`CATEGORY_CREATED`, ADR 0055 plan slice S20) at
    /// the end of the Space's current, active category list -- no
    /// caller-supplied neighbours, unlike [`Self::move_channel`]: a freshly
    /// created category has no existing position to be "between" yet, and
    /// every comparable product convention creates a new category at the
    /// bottom, leaving the caller free to reorder it afterwards the same
    /// way any existing category is reordered (nothing in ADR 0055 pins
    /// this down further; this is this slice's own conventional MVP
    /// choice). `order_key` is generated from the current active category
    /// list's own maximum key ([`authoring::next_category_placements`]); an
    /// archived category's key is excluded from that computation for the
    /// same reason [`Self::categories`] excludes it from what it returns --
    /// it is dead weight that should never influence where a new, live
    /// category lands. When that maximum key has no room left after it, the
    /// same batch re-keys the run of active categories respaced with the
    /// new one (`CATEGORY_UPDATED` with only `order_key`), so creating never
    /// runs out of keys.
    ///
    /// Fails with
    /// `ScopedRejectReason::CategoryCreatePermissionDenied` (surfaced as
    /// [`ScopedRoomError::Rejected`]) if the caller's account does not hold
    /// `manage_channels` in the room's governance.
    pub fn create_category(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        now_ms: u64,
    ) -> Result<RoomCategoryId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let (order_key, respaced) = authoring::next_category_placements(&state, room_id)?;

        let mut entropy = OsEntropy;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let category_body = RoomCategoryIdBody {
            version: WireVersion::new(),
            room_id,
            nonce,
        };
        let category_id = derive_room_category_id(&category_body)?;

        let action = RoomCategoryCreatedAction {
            version: WireVersion::new(),
            kind: RoomCategoryCreatedKind::GENESIS,
            category: category_body,
            name: RoomChannelName::new(name.to_string())?,
            order_key,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_created(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let mut batch = vec![signed];
        for (sibling_id, order_key) in respaced {
            let update = RoomCategoryUpdatedAction {
                version: WireVersion::new(),
                category_id: sibling_id,
                name: None,
                order_key: Some(order_key),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::category_updated(&update)?;
            let signed = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                &control,
                &batch,
                now_ms,
            )?;
            batch.push(signed);
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18/S20: a new category changes this Space's
        // own grouped/ordered channel list -- `Space` is the same scope
        // `create_channel`/`grant_channel_access` already publish for "the
        // channel list changed"; a category is now part of what that list
        // groups by, and it is also this new query's own
        // `ScopedRoomUseCases::categories` result.
        self.commit_operations(
            room_id,
            batch,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(category_id)
    }

    /// Renames `category_id` (`CATEGORY_UPDATED`, ADR 0055 plan slice S20;
    /// `order_key: None` always -- this method only ever renames, never
    /// reorders, so there is no caller-computed-key concern the way there
    /// is for [`Self::move_channel`]'s own placement). Does not check
    /// `category_id` locally before authoring: an unresolvable id is not
    /// this method's own concept to invent a refusal for, the way an
    /// unresolvable neighbour is for `move_channel` (the reducer has no
    /// notion of "neighbour" at all). The S3 reducer already has an exact,
    /// permanent, named verdict for an unknown category
    /// (`ScopedRejectReason::UnknownCategory`), so this defers to
    /// `governance::sign` rather than second-guessing it. Renaming an
    /// already-archived category is *not* itself
    /// rejected (archival and rename are independent per
    /// `hub_room`'s own reducer); it simply changes a name nothing
    /// currently displays until the category is unarchived, which nothing
    /// in this slice ever does -- an accepted, low-consequence write, not a
    /// caller error.
    ///
    /// Fails with `ScopedRejectReason::CategoryUpdatePermissionDenied`
    /// (surfaced as [`ScopedRoomError::Rejected`]) if the caller's account
    /// does not hold `manage_channels`.
    pub fn rename_category(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        category_id: RoomCategoryId,
        name: &str,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let action = RoomCategoryUpdatedAction {
            version: WireVersion::new(),
            category_id,
            name: Some(RoomChannelName::new(name.to_string())?),
            order_key: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_updated(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18/S20: same reasoning as `create_category`'s
        // own commit comment -- a rename changes this Space's own category
        // list.
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(operation_id)
    }

    /// Archives `category_id` (`CATEGORY_ARCHIVED`, ADR 0055 plan slice
    /// S20): terminal, like [`Self::cancel_invite`]'s own cancellation --
    /// nothing resurrects an archived category. Every channel currently
    /// placed into `category_id` is left exactly as admitted (this
    /// operation never touches any `CHANNEL_PLACEMENT_SET`); it simply now
    /// *reads* as uncategorised the next time [`Self::channels`] is
    /// queried, per that method's own resolution rule -- archiving a
    /// category must never make a channel disappear.
    ///
    /// Does not pre-check `category_id` locally, the same deferral
    /// [`Self::rename_category`]'s own doc explains: the S3 reducer already
    /// answers an unknown or already-archived category with an exact,
    /// permanent `Reject` (`ScopedRejectReason::UnknownCategory`/
    /// `CategoryAlreadyArchived`), so `governance::sign` surfaces it rather
    /// than this method guessing first. Fails with
    /// `ScopedRejectReason::CategoryArchivePermissionDenied` (surfaced as
    /// [`ScopedRoomError::Rejected`]) if the caller's account does not hold
    /// `manage_channels`.
    pub fn archive_category(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        category_id: RoomCategoryId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let action = RoomCategoryArchivedAction {
            version: WireVersion::new(),
            category_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::category_archived(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18/S20: same reasoning as `create_category`'s
        // own commit comment -- archiving changes this Space's own category
        // list and, transitively, how `Self::channels` groups every channel
        // that was placed into it; a single `Space` publish covers both,
        // since neither query caches anything `Space` would fail to
        // invalidate (see `Self::channels`'s own doc for why no additional
        // per-channel `SpaceChannel` scopes are enumerated here).
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(operation_id)
    }

    /// Sets `channel_id`'s placement (`CHANNEL_PLACEMENT_SET`, ADR 0055 plan
    /// slice S20): which category it sits in (`category_id`, `None` for
    /// uncategorised) and where, expressed as [`ScopedChannelNeighbors`]
    /// rather than a caller-computed
    /// [`hub_core::fractional_index::OrderKey`] -- a UI knows "put this
    /// channel after #general", never a byte string. The fresh key is
    /// generated from the neighbours' own *current* keys
    /// ([`authoring::resolve_move_placements`]), read fresh from the room's
    /// governance immediately before signing -- never stale, and never
    /// supplied by the caller.
    ///
    /// **Neighbour resolution failures** (checked locally, before anything
    /// is authored or signed -- neither is a concept the S3 reducer itself
    /// has a verdict for, since `RoomChannelPlacementSetAction` carries only
    /// the final `order_key`, never a neighbour reference):
    /// - [`ScopedRoomError::UnknownChannelNeighbor`]: a named neighbour is
    ///   not a channel this device's local state has admitted at all.
    /// - [`ScopedRoomError::ChannelNeighborWrongBucket`]: a named neighbour
    ///   is a real, known channel, but its own current *resolved* bucket
    ///   (exactly what [`Self::channels`] would currently show it grouped
    ///   under -- so an archived or dangling category placement counts as
    ///   uncategorised here too) is not the same bucket this move targets.
    ///   Neither is silently reinterpreted (dropping the bad side, using the
    ///   other neighbour's bucket instead, ...); both are a precise refusal
    ///   naming exactly which neighbour was the problem.
    ///
    /// **No room at the spot.** When no single key fits -- the spot has run
    /// out of room, or the neighbours share one key from concurrent moves
    /// or an older store -- the move becomes an atomic batch of placements
    /// that respaces the smallest run of siblings around the spot
    /// ([`authoring::resolve_move_placements`]). Each placement still
    /// requires the channel's ordinary management permission, and channels
    /// the account does not read are never re-placed, only kept as fixed
    /// bounds. So no number of moves can leave the order stuck, short of a
    /// spot hemmed in by such channels (below).
    /// **Stale neighbours.** [`ScopedRoomError::OrderKeyBoundReached`] when
    /// the two neighbours are no longer in that relative order, or no
    /// longer adjacent where a respacing is needed, because a concurrent
    /// move already changed one of them since the caller last read the
    /// list. Never panics and never silently places the channel somewhere
    /// the caller did not ask for.
    ///
    /// **Permission.** Fails with
    /// `ScopedRejectReason::ChannelPlacementPermissionDenied` (surfaced as
    /// [`ScopedRoomError::Rejected`], through `governance::sign`, exactly
    /// like every other permission failure in this module) if the caller's
    /// account does not hold `manage_channels`. A `channel_id` this
    /// reduction does not know as an existing channel at all is likewise
    /// left to `ScopedRejectReason::UnknownChannel`, never pre-checked here
    /// (the same deferral [`Self::rename_category`]'s own doc explains).
    pub fn move_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        category_id: Option<RoomCategoryId>,
        neighbors: ScopedChannelNeighbors,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.move_channel_with(
            device,
            room_id,
            channel_id,
            category_id,
            neighbors,
            false,
            now_ms,
        )
        .map(|(operation_id, _)| operation_id)
    }

    /// [`Self::move_channel`] into `category_id`, with a sync of the
    /// channel's permissions to it in the same batch (ADR 0061: a channel
    /// created in a category starts synced) when the local account holds
    /// `manage_roles`. Without it, or when the Space's rules refuse the sync
    /// (review G4), the move alone is made and the channel keeps its own
    /// permissions; the answer says whether the sync was made.
    pub fn move_channel_and_sync(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        category_id: RoomCategoryId,
        neighbors: ScopedChannelNeighbors,
        now_ms: u64,
    ) -> Result<(RoomOperationId, bool), ScopedRoomError> {
        self.move_channel_with(
            device,
            room_id,
            channel_id,
            Some(category_id),
            neighbors,
            true,
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn move_channel_with(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        category_id: Option<RoomCategoryId>,
        neighbors: ScopedChannelNeighbors,
        sync: bool,
        now_ms: u64,
    ) -> Result<(RoomOperationId, bool), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let placements = authoring::resolve_move_placements(
            &state,
            room_id,
            account_id,
            channel_id,
            category_id,
            neighbors,
        )?;
        let mut batch = Vec::with_capacity(placements.len());
        let mut operation_id = None;
        let mut scopes = vec![StateInvalidationScope::Space { room_id }];
        for (placed_channel_id, order_key) in placements {
            // The moved channel goes to `category_id`; a respaced sibling
            // keeps its own stored category (an archived or not yet known
            // one still reads as this bucket): only its key moves.
            let placed_category_id = if placed_channel_id == channel_id {
                category_id
            } else {
                state
                    .channel_placement(placed_channel_id)
                    .and_then(|placement| placement.category_id)
            };
            let action = RoomChannelPlacementSetAction {
                version: WireVersion::new(),
                category_id: placed_category_id,
                order_key,
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::channel_placement_set(&action)?;
            let signed = governance::sign(
                &self.app,
                device,
                authoring::channel_scope(room_id, placed_channel_id),
                &local_authority,
                &control,
                &batch,
                now_ms,
            )?;
            if placed_channel_id == channel_id {
                operation_id = Some(signed.unsigned.operation_id);
            }
            batch.push(signed);
            scopes.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id: placed_channel_id,
            });
        }
        let operation_id = operation_id.expect("placements include the moved channel");
        let manages_roles = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_ROLES));
        let mut synced = false;
        if sync && let Some(category) = category_id.filter(|_| manages_roles) {
            let action = hub_core::room_permission_controls::RoomChannelPermissionSyncSetAction {
                version: WireVersion::new(),
                category_id: Some(category),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::channel_permission_sync_set(&action)?;
            match governance::sign(
                &self.app,
                device,
                authoring::channel_scope(room_id, channel_id),
                &local_authority,
                &control,
                &batch,
                now_ms,
            ) {
                Ok(signed) => {
                    batch.push(signed);
                    scopes.push(StateInvalidationScope::SpaceList);
                    synced = true;
                }
                // A sync the rules refuse (a bit its author lacks) leaves the
                // move to stand alone.
                Err(ScopedRoomError::Rejected(_)) => {}
                Err(error) => return Err(error),
            }
        }

        // ADR 0055 plan slice S18/S20: a placement changes this Space's own
        // grouped/ordered channel list (`Space`, same as `create_category`)
        // and this one channel's own category/order fields on
        // `ScopedChannelSummary` -- the latter is exactly
        // `Self::grant_channel_access`'s own "a channel-specific attribute
        // changed" reasoning for also publishing `SpaceChannel`.
        if synced {
            // A sync can hand the channel's permissions to the category, a
            // loss: the batch records it and rotates when its author manages
            // channels and the line is old enough.
            let rotate = epoch_rotation::may_rotate(&state, account_id);
            self.author_loss_batch(device, local_authority, batch, rotate, scopes, now_ms)?;
        } else {
            let mut authorities = BTreeMap::new();
            authorities.insert((room_id, account_id), local_authority);
            self.commit_operations(room_id, batch, Vec::new(), &authorities, scopes)?;
        }

        Ok((operation_id, synced))
    }

    /// Issues `TARGET_INVITE_CREATED` for `target_account_id` and returns an
    /// out-of-band ticket carrying it (G15). ADR 0055 plan slice S31b:
    /// refused with [`ScopedRoomError::AccountBanned`] while an effective
    /// ban holds the target -- an invite authored now would admit no join,
    /// so the account must be unbanned first, and an invite authored after
    /// that unban names it among the Space's heads, which is exactly what
    /// lets the target's join through it take effect. ADR 0055 plan slice
    /// S41c: a deleted Space takes no invites
    /// ([`ScopedRoomError::SpaceArchived`]).
    ///
    /// The ticket carries no issuer endpoint hint (ADR 0055 plan slice
    /// S17b): this use case reads no network runtime, so it knows no live
    /// address, and the caller that shares the ticket attaches its own
    /// device's [`ScopedEndpointHint`] -- see [`ScopedInviteTicket`]'s own
    /// doc.
    pub fn invite(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target_account_id: AccountId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        let expires_at_ms = default_room_target_invite_expiry(now_ms)
            .ok_or(ScopedRoomError::InviteExpiryOverflow)?;
        self.invite_through(
            device,
            room_id,
            target_account_id,
            None,
            expires_at_ms,
            now_ms,
        )
    }

    /// [`Self::invite`], expiring at `expires_at_ms`, minted through the
    /// join link `link` when one is given (6e E1): the room's governance
    /// gives it effect only while the link admits (see
    /// `hub_room::governance`'s link rule), so a link that admits no more
    /// refuses the invite as `governance::sign` judges it.
    pub(super) fn invite_through(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target_account_id: AccountId,
        link: Option<RoomOperationId>,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_space(&state)?;
        // Moderation pack: a Space in lockdown admits nobody, and every
        // member would hold this invite without effect.
        self.refuse_locked_down(&state, room_id)?;
        onboarding::refuse_held(&state, account_id, now_ms)?;
        if state.is_banned(target_account_id) {
            return Err(ScopedRoomError::AccountBanned {
                room_id,
                account_id: target_account_id,
            });
        }
        self.require_new_member_capacity(&state, target_account_id)?;
        let mut entropy = OsEntropy;
        let mut invite_nonce = [0_u8; 32];
        entropy.fill(&mut invite_nonce)?;
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id,
            invite_nonce,
            expires_at_ms,
            ext: RoomTargetInviteExt {
                link,
                generation: member_moderation::invite_generation(&state),
                ..RoomTargetInviteExt::default()
            },
        };
        let control = RoomScopedControlAction::target_invite_created(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: an invite advances this Space's own
        // governance scope, so its room-wide scope is invalidated on the
        // same general principle every other governance-scope commit in
        // this module follows. There is no dedicated invite/join-request
        // projection to target more narrowly here the way legacy's
        // `SpaceJoinRequests` does -- approval joins are out of scope for
        // this slice, per the plan doc's own "S7 decisions" -- and the
        // inviter's own Space list is unaffected (they already had this
        // Space).
        self.commit_one(
            room_id,
            signed.clone(),
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(ScopedInviteTicket {
            room_id,
            invite_operation: signed,
            issuer_endpoint_hint: None,
        })
    }

    /// Issues `TARGET_INVITE_CANCELLED` for `invite_operation_id`, withdrawing
    /// a target invite before it is redeemed (ADR 0055 plan slice S19: the
    /// carrier, its `hub_room` authorization and the Space state's own
    /// `cancelled` field already existed; this method is the missing
    /// app-level use case the plan doc calls out).
    ///
    /// **Who may cancel.** Exactly
    /// `hub_room::scoped_space::authorize_target_invite_cancelled` decides
    /// this -- never re-implemented or second-guessed here, the same
    /// deferral `Self::invite` itself relies on for issuance. Its rule
    /// (conventional MVP choice; no ADR text pins this down further):
    /// cancellation follows the same `INVITE` permission bit as issuance,
    /// not issuer identity, so the owner or *any* other member holding
    /// `INVITE` may withdraw an invite it did not itself issue. A caller
    /// without `INVITE` is refused with
    /// `ScopedRejectReason::InvitePermissionDenied`, surfaced as
    /// [`ScopedRoomError::Rejected`] through `governance::sign`, exactly like
    /// every other permission failure in this module.
    ///
    /// **Body.** `RoomTargetInviteCancellationAction` carries nothing but
    /// `invite_operation_id` -- [`hub_room::GovernanceState::invite`]'s own
    /// key -- so there is no other field to source from local state.
    ///
    /// **Refusal is typed per case, not one confusing catch-all:**
    /// - An `invite_operation_id` this device's own governance does not know
    ///   as an invite at all
    ///   ([`hub_room::GovernanceState::invite`] returns `None`) is caught
    ///   here, before anything is authored or signed, as
    ///   [`ScopedRoomError::InviteNotFound`] -- see that variant's own doc
    ///   for why this needed a new variant rather than reusing `Pending`.
    /// - An already-cancelled invite (this call or an earlier one, from any
    ///   device) is refused with
    ///   `ScopedRejectReason::TargetInviteAlreadyCancelled`: unlike
    ///   `Self::ensure_writer_lane`'s "ensure" idempotence, a repeat
    ///   cancellation is a caller error this typed refusal names precisely,
    ///   never a silent no-op.
    /// - An already-accepted invite is refused with
    ///   `ScopedRejectReason::TargetInviteAlreadyAccepted` -- the same check
    ///   `authorize_target_invite_accepted` makes in the other direction, so
    ///   acceptance and cancellation can never both land for one invite
    ///   regardless of arrival order.
    ///
    ///   Both of the last two are already exactly the typed vocabulary this
    ///   module's every other admission-time refusal uses
    ///   ([`ScopedRoomError::Rejected`] wrapping the reducer's own
    ///   `ScopedRejectReason`), so only the first case above needed a new
    ///   `ScopedRoomError` variant.
    ///
    /// **Invalidation (S18).** Publishes only `Space { room_id }`, on
    /// `Self::invite`'s own reasoning: cancellation advances the Space's
    /// governance scope and nothing else; there is no dedicated
    /// invite/join-request projection to target more narrowly (approval
    /// joins stay out of scope for this slice); and it changes no local
    /// account's own Space list.
    pub fn cancel_invite(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        invite_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let pending = state.group_pending_approvals().any(|(id, record)| {
            id == invite_operation_id
                && matches!(
                    hub_core::room_scoped_control::decode_room_scoped_control_action(record),
                    Ok(hub_core::room_scoped_control::DecodedRoomScopedControlAction::TargetInviteCreated(_))
                )
        });
        if state.invite(invite_operation_id).is_none() && !pending {
            return Err(ScopedRoomError::InviteNotFound {
                room_id,
                invite_operation_id,
            });
        }

        let action = RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_cancelled(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: cancellation advances this Space's own
        // governance scope, so its room-wide scope is invalidated on the
        // same general principle `invite`'s own commit follows -- see that
        // method's own comment above. No dedicated invite/join-request
        // projection exists to target more narrowly, and the canceller's
        // own Space list is unaffected (they already had this Space).
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(operation_id)
    }

    /// Cancels, as `device`, every open targeted invite `device` itself
    /// issued in `room_id` that expired by `now_ms` beyond the allowed clock
    /// skew, each with a signed `TARGET_INVITE_CANCELLED`
    /// ([`Self::cancel_invite`]), so an acceptance signed after the
    /// cancellation is seen has no effect whatever time it claims (security
    /// hunt 2026-11-12, #10). Only the issuing device cancels, so an invite
    /// gets one cancellation, not one per sibling, and the skew margin keeps
    /// a device whose clock runs fast from cancelling an invite its invitee
    /// may still accept in time (adversarial review 2026-11-12, G6). Returns
    /// when the earliest of its open invites still ahead is due, `None` for
    /// none. Reads the open invites only, never the members; an account that
    /// may no longer invite cancels nothing, as it could not. One
    /// cancellation that fails is logged and the rest go on.
    pub(super) fn cancel_expired_own_invites(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|permissions| permissions.contains(RoomPermissions::INVITE))
        {
            return Ok(None);
        }
        let issuer_device = device.device_id();
        let (expired, ahead): (Vec<_>, Vec<_>) = state
            .open_invites_by(account_id)
            .filter(|(_, invite)| invite.issuer_device_id == issuer_device)
            .map(|(invite_id, invite)| {
                let due_ms = invite
                    .expires_at_ms
                    .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
                (invite_id, due_ms)
            })
            .partition(|(_, due_ms)| now_ms >= *due_ms);
        drop(state);
        for (invite_id, _) in expired {
            if let Err(error) = self.cancel_invite(device, room_id, invite_id, now_ms) {
                tracing::warn!(
                    room = ?room_id,
                    invite = ?invite_id,
                    ?error,
                    "scoped sweep: cancelling an expired invite failed"
                );
            }
        }
        Ok(ahead.into_iter().map(|(_, due_ms)| due_ms).min())
    }

    /// Signs a `SignedRoomTargetJoinRequest` naming `ticket`'s invite. Not
    /// itself admitted anywhere: it travels inline inside the
    /// `TARGET_INVITE_ACCEPTED` operation [`Self::accept_join`] produces
    /// (G3), so every replica can verify the join without a side channel.
    pub fn request_join(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        now_ms: u64,
    ) -> Result<SignedRoomTargetJoinRequest, ScopedRoomError> {
        let state = governance::state(&self.app, ticket.room_id)?;
        let local_authority = self.local_account_authority(ticket.room_id)?;
        let account_id = local_authority.account_id();
        self.require_new_member_capacity(&state, account_id)?;
        // G4: every join path stores the 30-day default before it starts,
        // unless the device already chose a window (the link dialog does).
        if self
            .app
            .store()
            .room_scoped_history_window_row(ticket.room_id)?
            .is_none()
        {
            self.app.store().put_room_scoped_history_window(
                ticket.room_id,
                hub_store::RoomScopedHistoryWindow::at(
                    hub_store::RoomScopedHistoryChoice::Last30Days,
                    now_ms,
                ),
            )?;
        }
        let manifest_id = local_authority.current_manifest().manifest_id;

        let mut entropy = OsEntropy;
        let mut request_nonce = [0_u8; 32];
        entropy.fill(&mut request_nonce)?;
        let unsigned = RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: ticket.room_id,
            invite_operation_id: ticket.invite_operation.unsigned.operation_id,
            requester_account_id: account_id,
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_manifest_id: manifest_id,
            request_nonce,
            requested_at_ms: now_ms,
        };
        Ok(device.sign_room_target_join_request(unsigned)?)
    }

    /// Produces and admits the invited account's own `TARGET_INVITE_ACCEPTED`
    /// operation, carrying `request` inline (G3). The invitee's store must
    /// already have admitted `ticket.invite_operation` (typically through
    /// [`Self::import_operations`]) or this returns
    /// [`ScopedRoomError::Pending`]. ADR 0055 plan slice S31b: refused with
    /// [`ScopedRoomError::AccountBanned`], before anything is signed, while
    /// this device's own state holds an effective ban of the local account.
    /// A rejoin after a kick, leave or lifted ban continues this device's
    /// own Space-scope chain and names the Space's current heads -- the
    /// denial and any unban among their past -- which is exactly what lets
    /// the new membership, and every later operation of this account, take
    /// effect.
    pub fn accept_join(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        request: SignedRoomTargetJoinRequest,
        now_ms: u64,
    ) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
        let room_id = ticket.room_id;
        let _slot = self.app.reserve_space_action(room_id)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        if state.is_banned(account_id) {
            return Err(ScopedRoomError::AccountBanned {
                room_id,
                account_id,
            });
        }
        self.require_new_member_capacity(&state, account_id)?;
        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: ticket.invite_operation.unsigned.operation_id,
            target_account_id: account_id,
            request,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: accepting an invite makes this Space
        // newly mine, so, like `create_space`, both the Space list and this
        // Space's own detail scope are invalidated -- for this local
        // account. Every *other* member only learns of the new member once
        // they admit this same operation over sync, which is
        // `admission::ScopedRoomUseCases::admit_batch`'s own S18 publish,
        // never `SpaceList` for them (see that method's own comment: their
        // own Space list does not change).
        self.commit_one(
            room_id,
            signed.clone(),
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        )?;
        // ADR 0055 plan slices S37c and S37d: joined here, which the session
        // runtime records in the account's Space directory.
        self.record_space_origin(room_id, hub_store::RoomScopedRoomOrigin::Joined);
        self.app.scoped_room_runtime.membership_changes().publish();

        Ok(signed)
    }

    /// Builds and signs the invited account's own `TARGET_INVITE_ACCEPTED`
    /// operation from `ticket` and `request` (G3/decision 16: the
    /// invited account authors its own acceptance), without reading or
    /// mutating any local scoped-room state and without committing
    /// anything. Unlike [`Self::accept_join`], this never goes through
    /// `governance::sign`: this is the S11b2 join exchange's own builder, for
    /// a joiner that may hold no local Space state to authorize against --
    /// this operation's own admission is entirely the issuer's responsibility
    /// (`admit_batch`, over the wire), and this device's own copy is
    /// admitted later, the same way any other catch-up history is, once the
    /// ordinary sync loop delivers it back.
    ///
    /// The operation continues this device's own Space-scope chain
    /// ([`authoring::next_author_step`] over the local store): `author_seq`
    /// 1 with no predecessor for a first-time joiner, the step after its last
    /// operation for a device rejoining after a kick, leave or lifted ban
    /// (ADR 0055 plan slice S31b), whose earlier chain that denial's cutoff
    /// already names -- restarting at 1 would fork it. Its one causal parent
    /// is the ticket's invite: the joiner cannot know the issuer's heads, and
    /// the invite, authored after any denial or unban it must follow, brings
    /// them into the acceptance's causal past, which is what lets a rejoined
    /// member's later operations take effect again. The reducer admits the
    /// acceptance itself on its explicit `invite_operation_id`
    /// (`hub_room::scoped_space::authorize_target_invite_accepted`), so the
    /// parent adds a dependency the issuer always holds and nothing more.
    pub fn sign_target_invite_acceptance(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        request: SignedRoomTargetJoinRequest,
        now_ms: u64,
    ) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
        let room_id = ticket.room_id;
        self.app.check_space_action(room_id)?;
        let state = governance::state(&self.app, room_id)?;
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        self.require_new_member_capacity(&state, account_id)?;
        let manifest_id = local_authority.current_manifest().manifest_id;
        let space = authoring::space_scope(room_id);
        let (author_seq, previous) = authoring::next_author_step(
            self.app.store(),
            space,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let invite_operation_id = ticket.invite_operation.unsigned.operation_id;

        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id,
            target_account_id: account_id,
            request,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action)?;
        // ADR 0055 plan slice S46m: the acceptance's header comes from its
        // invite alone, which the joiner holds before anything else of the
        // Space (`hub_room::acceptance_header`).
        let invite = GovernanceInput::from_operation(Arc::new(ticket.invite_operation.clone()))
            .map_err(|_| {
                ScopedRoomError::Rejected(ScopedRejectReason::InvalidTargetInviteContext)
            })?;
        let decoded = control.decode()?;
        let draft = hub_room::GovernanceDraft {
            scope: space,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_seq,
            action: &decoded,
        };
        let header = hub_room::acceptance_header(invite_operation_id, &invite.header, &draft)?;
        let record = GovernanceRecord {
            header,
            action: control,
        };
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: space,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(vec![invite_operation_id])?,
            authority: authoring::space_authority(room_id)?,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&record)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        Ok(
            device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            })?,
        )
    }

    /// Run the normal bundle discovery jobs for an offline scale fixture
    /// that has no live sweep worker.
    #[cfg(feature = "scale-lab")]
    pub fn lab_discover_bundle_sources(&self, room_id: RoomId) -> Result<(), ScopedRoomError> {
        key_bundle_sources::drain_for_test(&self.app, room_id)
    }

    /// Finishes the action's required owned work before authoring. A genuinely
    /// large backlog stays Pending after the shared deadline and is safe to retry.
    fn settle_permissions_held(
        &self,
        room_id: RoomId,
        target: PermissionTarget,
    ) -> Result<(), ScopedRoomError> {
        if !target.pending(self.app.store(), room_id)? {
            return Ok(());
        }
        index::settle_permissions_held(
            &self.app,
            room_id,
            target,
            index::PERMISSION_SETTLE_BUDGET,
        )?;
        if !self.app.scoped_room_runtime.pending_ids(room_id).is_empty() {
            admission::arm_pending_sweep_now(&self.app, room_id);
        }
        Ok(())
    }

    /// [`Self::settle_permissions_held`] for a caller that holds no room lock
    /// yet, as one that reads before it locks: takes the lock for exactly
    /// that, and only when there is work.
    fn settle_permissions(
        &self,
        room_id: RoomId,
        target: PermissionTarget,
    ) -> Result<(), ScopedRoomError> {
        if !target.pending(self.app.store(), room_id)? {
            return Ok(());
        }
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, target)
    }

    /// Opens this device's writer lane for `channel_id`
    /// (`WRITER_LANE_CONTROL` OPENED): the lane of the caller's own current
    /// membership incarnation, while it holds access to the channel (ADR 0055
    /// plan slice S34b, decision 31). Idempotent, matching the "ensure"
    /// naming: a lane this device's local state already shows open is
    /// reported as success without authoring anything. The reducer itself
    /// would admit a second `OPENED` as a no-op (ADR 0055 plan slice S28b),
    /// so this check is what keeps the lane from being opened twice, never an
    /// admission rule. Refused before anything is signed in a deleted channel
    /// or Space (ADR 0055 plan slice S41c,
    /// `channel_settings::require_live_channel`).
    ///
    /// Whether the lane is open is one read of its chain in the content
    /// index, and the `OPENED` is judged there by its lane position, as
    /// every writer-lane operation is (ADR 0055 plan slice S46d,
    /// `index::require_content`), never by a fold of the channel's content.
    pub fn ensure_writer_lane(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let store = self.app.store();

        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        channel_settings::require_live_channel(&context_state, channel_id)?;
        let membership = context_state
            .channel_lane_basis(channel_id, account_id)
            .ok_or(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            })?;

        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        let lane = LaneChainId {
            channel_id,
            account_id,
            membership,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        if index::lane_open(store, room_id, lane)? {
            return self.anchor_lane(device, &local_authority, &context_state, lane, now_ms);
        }

        // P-SPACE-AUTHZ: the lane's operations are written under this
        // device's governance from its first one on.
        let anchor = authoring::current_anchor(store, &context_state, room_id, Some(channel_id))?;
        let step = authoring::next_step_after(store, writer, account_id, device, &[])?;
        let signed =
            authoring::sign_writer_opened(device, &local_authority, writer, step, anchor, now_ms)?;
        index::require_content(&self.app, room_id, &signed)?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: no invalidation scopes. Opening a writer
        // lane has no observable projection effect of its own -- no message
        // exists yet, and nothing in `ScopedChannelSummary`/`ScopedSpaceMember`
        // reflects whether a member's writer lane is open -- so, per the
        // S18 brief's own "if it is observable" test, nothing is published
        // here; `send_text` publishes once a lane's first genuinely visible
        // effect (a message) exists.
        self.commit_one(room_id, signed, Vec::new(), &authorities, Vec::new())?;
        Ok(())
    }

    /// Anchors `lane`, this device's open writer lane, at the governance it
    /// holds now in `state` (P-SPACE-AUTHZ section 1): one `ANCHORED`
    /// operation, committed alone, when the lane's last anchor misses a loss
    /// reaching the lane or the anchor of its channel's current key epoch,
    /// so what it writes next is judged by every loss it has admitted and
    /// rests on the epoch it encrypts under, or when the last anchor is
    /// [`ANCHOR_REFRESH_MS`] old, or it misses a learned filter or pacing rule.
    /// The caller holds the room lock.
    pub(super) fn anchor_lane(
        &self,
        device: &DeviceKeyBundle,
        author: &Arc<AcceptedRoomAccountAuthority>,
        state: &GovernanceState,
        lane: LaneChainId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let room_id = author.room_id();
        let store = self.app.store();
        if let Some((anchor_seq, current, anchored_at_ms)) =
            index::lane_anchor_at(store, room_id, lane, u64::MAX)?
        {
            let heads = index::anchor_heads(&current);
            // P-RANGED-HISTORY: a lane writing goes on from a fresh anchor at
            // least daily, which bounds how far below a joiner's history
            // window its chain is served from (`index::history_seed`).
            let mut stale = anchored_at_ms.saturating_add(ANCHOR_REFRESH_MS) <= now_ms;
            // A1: and at most every 24 operations, so a segment fits a page.
            if !stale {
                let lane_scope =
                    hub_core::room_scope::derive_room_scope_id(&authoring::writer_scope(
                        room_id,
                        lane.channel_id,
                        lane.account_id,
                        lane.membership,
                    ))?;
                if let Some((tip_seq, _)) = index::lane_chain_tip(
                    store,
                    lane_scope,
                    lane.device_id,
                    lane.device_generation,
                )? {
                    stale = tip_seq.saturating_sub(anchor_seq) >= ANCHOR_EVERY_OPERATIONS;
                }
            }
            // P-MODERATION-SCALE: a lane anchored before a purge of its own
            // account is written under it again, so what it writes next is
            // not covered by it; and before a grant of it, so what it writes
            // next is judged with that grant (`index`'s `exempt_at`).
            let purges = state
                .moderation()
                .purges_of(lane.account_id)
                .iter()
                .map(|purge| purge.operation_id);
            let grants: Vec<RoomOperationId> =
                GovernanceView::incarnation_grants(state, lane.account_id, lane.membership)
                    .map(|grant| grant.grant_operation_id)
                    .collect();
            let ownership = (GovernanceView::owner(state)
                == Some((lane.account_id, lane.membership)))
            .then(|| GovernanceView::owner_record(state))
            .flatten();
            // A new revision must bind the filter the composer has seen.
            let filters = state
                .word_filter_settings()
                .into_iter()
                .chain(state.word_filter_pages())
                .map(|version| version.operation_id);
            let pacing = state
                .moderation()
                .pacing_versions(lane.channel_id)
                .map(|version| version.operation_id);
            // Space onboarding: the version in force and the incarnation's
            // acceptances, so what it writes next is judged under the
            // onboarding its device holds (`index`'s onboarding cover).
            let onboarding = state
                .moderation()
                .onboarding()
                .map(|version| version.operation_id)
                .into_iter()
                .chain(
                    state
                        .moderation()
                        .onboarding_acceptances(lane.membership)
                        .iter()
                        .map(|acceptance| acceptance.operation_id),
                );
            // What it writes after a lifted timeout rests on the lift: a member that does not
            // hold it yet waits for it instead of judging the message still timed out.
            // One still in force needs no basis: nothing is written under it.
            let moderation = state.moderation();
            let lifted = moderation
                .timeout_until_at(lane.account_id, now_ms)
                .is_none();
            let timeouts = moderation
                .timeouts_of(lane.account_id)
                .iter()
                .filter(|_| lifted)
                .map(|timeout| timeout.operation_id);
            let losses = hub_room::lane_losses(state, &lane);
            for loss in losses
                .into_iter()
                .chain(purges)
                .chain(grants)
                .chain(ownership)
                .chain(filters)
                .chain(pacing)
                .chain(onboarding)
                .chain(timeouts)
            {
                if stale {
                    break;
                }
                stale = !governance::anchor_holds(&self.app, room_id, &heads, loss)?;
            }
            if !stale
                && let Some(epoch) = state.channel_key_epoch(lane.channel_id)
                && let Some(required) =
                    governance::record_anchor_heads(&self.app, room_id, epoch.operation_id)?
            {
                stale = !governance::anchor_covers(&self.app, room_id, &heads, &required)?;
            }
            if !stale {
                return Ok(());
            }
        }
        let anchor = authoring::current_anchor(store, state, room_id, Some(lane.channel_id))?;
        let writer =
            authoring::writer_scope(room_id, lane.channel_id, lane.account_id, lane.membership);
        let step = authoring::next_step_after(store, writer, lane.account_id, device, &[])?;
        let anchored =
            authoring::sign_writer_anchored(device, author, writer, step, anchor, now_ms)?;
        index::require_content(&self.app, room_id, &anchored)?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, lane.account_id), Arc::clone(author));
        self.commit_one(room_id, anchored, Vec::new(), &authorities, Vec::new())
    }

    /// Frames `text` as a [`ChannelMessagePayload`] (ADR 0055 plan slice
    /// S23, decision 21; see [`channel_message_payload`]) and encrypts
    /// that framed body as one channel object (S2, at most 32 KiB), authors
    /// the `MESSAGE` operation carrying its `MESSAGE_CREATED` publication in
    /// the author's writer lane, and commits it with no per-message key
    /// grant at all (ADR 0055 decision 20): the content key is
    /// instead derived from the channel's current epoch key
    /// ([`hub_crypto::derive_channel_message_key`], via
    /// [`hub_crypto::encrypt_channel_object_with_epoch`]), which every
    /// current member's device already holds a grant for from
    /// [`Self::create_channel`]/[`Self::grant_channel_access`]. The
    /// publication binds that epoch's id (ADR 0055 plan slice S32), which is
    /// what a reader resolves the key of. Fails with
    /// [`ScopedRoomError::NoChannelKeyEpoch`] if the channel has no admitted
    /// epoch yet (unreachable through this slice's own `create_channel`) or
    /// [`ScopedRoomError::ChannelEpochKeyUnavailable`] if this device cannot
    /// itself resolve that epoch's key yet (see
    /// [`Self::resolve_channel_epoch_key`]). ADR 0055 plan slice S34d: refused
    /// before anything is signed with [`ScopedRoomError::NoChannelAccess`]
    /// when the local account does not read the channel, and with
    /// [`ScopedRoomError::Rejected`] carrying `ChannelReadOnly` when it
    /// reads it only (`authoring::writing_membership`), as [`Self::edit_text`]
    /// is, and with [`ScopedRoomError::WordFilterBlocked`] when the Space's
    /// word filter blocks `text` (test round 1, T34, `word_filter`).
    ///
    /// ADR 0055 plan slice S32: before anything is encrypted, the send
    /// path's rotation hook ([`Self::refresh_channel_epoch`]) gives the
    /// channel a new epoch if its current one reached an account that lost
    /// access, when the local account holds `manage_channels` -- see
    /// `epoch_rotation`'s module doc.
    ///
    /// This slice authors no attachments yet (ADR 0055 plan slice S23b2), so
    /// the framed payload always carries an empty attachment list; `text`
    /// alone is checked against the payload's own
    /// [`hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES`]
    /// bound, by [`channel_message_payload`], before this method ever signs
    /// anything -- surfacing as [`ScopedRoomError::Limit`] (a
    /// `LimitError::StringBytes`), the framed successor to the old bare-UTF8
    /// format's implicit
    /// [`hub_crypto::channel_object::ChannelObjectCryptoError::PlaintextTooLarge`]
    /// object-ceiling check: the binding bound is now the payload's own,
    /// smaller text bound, not the object's.
    /// Word-filter preflight before opening a writer lane. Probation requires
    /// the actual channel, incarnation and anchor and is checked before content signing.
    pub fn refuse_unsendable_text(
        &self,
        room_id: RoomId,
        text: &str,
    ) -> Result<(), ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        self.refuse_blocked_text(&state, text, &[])
    }

    pub fn send_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.author_text(
            device,
            room_id,
            channel_id,
            text,
            &[],
            None,
            None,
            now_ms,
            None,
            None,
        )
    }

    /// Sends one GIPHY GIF reference (test round 1, GIFs, design slice D4)
    /// as a normal channel message: the protocol fallback text `GIF`, no
    /// attachments, and the even extension field 10 carrying the reference
    /// through an older client as the word `GIF`. Every send check
    /// [`Self::send_text`] runs still applies -- read access, `send_message`,
    /// probation, slow mode, a text channel, a live Space and epoch
    /// rotation -- except the word filter on the text: `GIF` is protocol
    /// text, not the author's words, so a Space that filters that word never
    /// holds every GIF for review. The title is the author's words (review
    /// M9): a blocked title is refused here and masked or held by readers.
    /// The title is not indexed or searched.
    #[allow(clippy::too_many_arguments)]
    pub fn send_gif(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        gif: GiphyGif,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        gif.validate().map_err(|_| ScopedRoomError::InvalidGif)?;
        let state = governance::state(&self.app, room_id)?;
        self.refuse_blocked_text(&state, gif.title.as_str(), &[])?;
        let ext = ChannelMessagePayloadExt {
            gif: Some(ChannelMessageGif {
                version: WireVersion::new(),
                gif,
            }),
            thread: thread.map(Some),
            ..Default::default()
        };
        let payload = ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(ChannelMessageText::new("GIF".to_owned())?),
            attachments: BoundedVec::new(Vec::new())?,
            ext,
        };
        self.author_message(
            device, room_id, channel_id, "GIF", payload, reply_to, None, now_ms, false, None,
        )
    }

    /// #220: [`Self::send_text`] with the text's references, byte ranges of
    /// `text`.
    #[allow(clippy::too_many_arguments)]
    pub fn send_text_with_refs(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        now_ms: u64,
        link_preview: Option<&hub_core::link_preview::LinkPreview>,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.author_text_previewed(
            device,
            room_id,
            channel_id,
            text,
            refs,
            None,
            None,
            now_ms,
            None,
            None,
            link_preview,
        )
    }

    /// [`Self::send_text`] for a message answering the message
    /// `target_operation_id` creates in the same channel (test round 1,
    /// T20): the reference rides in the encrypted body after the payload.
    /// Refused before anything is signed with
    /// [`ScopedRoomError::ReplyTargetOutsideChannel`] for a target this
    /// device stores elsewhere (`replies`' module doc).
    pub fn send_reply(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        target_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let reply_to = Some(target_operation_id);
        self.author_text(
            device,
            room_id,
            channel_id,
            text,
            &[],
            reply_to,
            None,
            now_ms,
            None,
            None,
        )
    }

    /// #220: [`Self::send_reply`] with the text's references.
    #[allow(clippy::too_many_arguments)]
    pub fn send_reply_with_refs(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        target_operation_id: RoomOperationId,
        now_ms: u64,
        link_preview: Option<&hub_core::link_preview::LinkPreview>,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.author_text_previewed(
            device,
            room_id,
            channel_id,
            text,
            refs,
            Some(target_operation_id),
            None,
            now_ms,
            None,
            None,
            link_preview,
        )
    }

    /// [`Self::send_text`], or [`Self::send_reply`] when `reply_to` names the
    /// message it answers, for the send request `request_id` this device's
    /// user made (FE-02): the commit drops the request's unsent row and keeps
    /// the message as its receipt, in one write. A request that committed
    /// already answers with that message and commits nothing, so a retry --
    /// after a crash between the commit and the answer, or after an answer
    /// that was lost -- never sends a second message. A receipt for a
    /// message elsewhere is [`ScopedRoomError::SendRequestMismatch`]. LOW-2:
    /// only a request no receipt answers opens this device's writer lane
    /// ([`Self::ensure_writer_lane`]), so a retry of one that committed
    /// answers even where the lane could no longer be opened.
    ///
    /// `mentions`, the accounts the mention picker picked, are told of the
    /// message ([`Self::notify_mentions`], best effort) only when this call
    /// authored it: a receipt's answer sends no notice again. `refs` are the
    /// message's references, byte ranges of `text` (#220,
    /// `text_refs::author_text_refs`).
    #[allow(clippy::too_many_arguments)]
    pub fn send_text_completing_send(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        mentions: &[AccountId],
        request_id: hub_store::SendRequestId,
        now_ms: u64,
        link_preview: Option<&hub_core::link_preview::LinkPreview>,
    ) -> Result<ScopedRequestSent, ScopedRoomError> {
        let request = hub_store::PendingSendRequest {
            owner: hub_store::PendingSendOwner {
                account_id: self.local_account_authority(room_id)?.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            request_id,
        };
        let answered = |receipt| {
            sent_by_receipt(receipt, room_id, channel_id).map(|sent| ScopedRequestSent {
                sent,
                authored: false,
            })
        };
        if let Some(receipt) = self.app.store().send_receipt(request.owner, request_id)? {
            return answered(receipt);
        }
        self.refuse_unsendable_text(room_id, text)?;
        self.ensure_writer_lane(device, room_id, channel_id, now_ms)?;
        let sent = match self.author_text_previewed(
            device,
            room_id,
            channel_id,
            text,
            refs,
            reply_to,
            Some(request),
            now_ms,
            None,
            thread,
            link_preview,
        ) {
            Err(ScopedRoomError::Admission(hub_store::RoomScopedAdmissionError::PendingSend(
                hub_store::PendingSendError::AlreadySent(receipt),
            ))) => return answered(*receipt),
            result => result?,
        };
        if !mentions.is_empty()
            && let Err(error) =
                self.notify_mentions(room_id, channel_id, sent.operation_id, mentions)
        {
            tracing::debug!(?error, "scoped send: the mention notices did not go out");
        }
        Ok(ScopedRequestSent {
            sent,
            authored: true,
        })
    }

    /// The one text-message authoring behind [`Self::send_text`] and
    /// [`Self::send_reply`], completing `completes` in its commit when given
    /// ([`Self::send_text_completing_send`]).
    #[allow(clippy::too_many_arguments)]
    fn author_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        completes: Option<hub_store::PendingSendRequest>,
        now_ms: u64,
        poll: Option<&polls::PollDraft>,
        thread: Option<RoomOperationId>,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.author_text_previewed(
            device, room_id, channel_id, text, refs, reply_to, completes, now_ms, poll, thread,
            None,
        )
    }

    /// [`Self::author_text`] carrying `link_preview`, the preview of a link in `text` its sender
    /// built (`hub_core::link_preview`, the payload's even field 34). A preview with a
    /// thumbnail needs an attachment ([`Self::send_text_with_link_thumbnail`]); one that no
    /// longer fits the text as authored (#220 may rewrite it) is left out, and the message
    /// goes without it.
    #[allow(clippy::too_many_arguments)]
    fn author_text_previewed(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        completes: Option<hub_store::PendingSendRequest>,
        now_ms: u64,
        poll: Option<&polls::PollDraft>,
        thread: Option<RoomOperationId>,
        link_preview: Option<&hub_core::link_preview::LinkPreview>,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let local_account = self.local_account_authority(room_id)?.account_id();
        let context_state = governance::state(&self.app, room_id)?;
        // #220: before anything is judged or signed, the references this
        // account may make, and no private channel's name in the text.
        let (text, refs) =
            text_refs::author_text_refs(&context_state, local_account, channel_id, text, refs);
        let mut payload = channel_message_payload(&text, &refs)?;
        if poll.is_some() {
            payload.ext.poll = Some(PollMarker {
                version: WireVersion::new(),
            });
        }
        payload.ext.thread = thread.map(Some);
        payload.ext.link_preview = link_preview
            .filter(|preview| {
                poll.is_none()
                    && preview.thumbnail.is_none()
                    && preview.for_message(&text, &[]).is_ok()
            })
            .cloned();
        self.author_message(
            device, room_id, channel_id, &text, payload, reply_to, completes, now_ms, true, poll,
        )
    }

    /// Sends `text` forwarded from another chat as a new message of this account in
    /// `channel_id` of `room_id`: the payload's even field 32 labels it forwarded, display only,
    /// naming neither the original author nor the chat. It carries no references (a mention of
    /// the source chat means nothing here), no reply and no thread; every send check a normal
    /// message meets still applies -- read access, `send_message`, probation, slow mode, the
    /// word filter and AutoMod.
    pub fn send_forwarded_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let mut payload = channel_message_payload(text, &[])?;
        payload.ext.forwarded = Some(());
        self.author_message(
            device, room_id, channel_id, text, payload, None, None, now_ms, true, None,
        )
    }

    /// Runs a bot's slash command in `channel_id` of `room_id` (docs/design/bot-accounts.md,
    /// "Commands"), in the thread `thread` when one is named: one `MESSAGE_CREATED` whose payload
    /// carries `invocation` and whose text is `fallback_text`, the readable `/<name> …` line an
    /// older build shows, signed by `device`. The bot must be a current member of the Space and
    /// the text must start with `/<name>`. Space pacing, timeouts and the word filter apply as
    /// to any message.
    #[allow(clippy::too_many_arguments)]
    pub fn send_bot_command(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread: Option<RoomOperationId>,
        invocation: hub_core::bot_commands::BotInvocation,
        fallback_text: &str,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let prefix = format!("/{}", invocation.name.as_str());
        let fallback_names = fallback_text == prefix
            || fallback_text
                .strip_prefix(&prefix)
                .is_some_and(|rest| rest.starts_with(' '));
        if !state.is_member(invocation.bot)
            || !fallback_names
            || invocation.validate_shape().is_err()
        {
            return Err(ScopedRoomError::InvalidBotCommand);
        }
        let mut payload = channel_message_payload(fallback_text, &[])?;
        payload.ext.bot_command = Some(invocation);
        payload.ext.thread = thread.map(Some);
        self.author_message(
            device,
            room_id,
            channel_id,
            fallback_text,
            payload,
            None,
            None,
            now_ms,
            true,
            None,
        )
    }

    /// Sends a bot's message in `channel_id` of `room_id` (docs/design/bot-accounts.md, "Embeds
    /// and components"): `text`, the readable fallback an older build shows, with `rich`'s
    /// embeds and components, in the thread `thread` or as a reply to `reply_to` when named.
    /// Only an account that declares itself automated sends one ([`ScopedRoomError::NotABot`]);
    /// an embed thumbnail needs attachments, which [`ScopedStagedAttachments::set_bot_rich`]
    /// commits. Space pacing, timeouts and the word filter apply as to any message.
    #[allow(clippy::too_many_arguments)]
    pub fn send_bot_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread: Option<RoomOperationId>,
        reply_to: Option<RoomOperationId>,
        text: &str,
        rich: ScopedBotRich,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        if !member_profiles::local_automated(&self.app, self.local_account_id()?) {
            return Err(ScopedRoomError::NotABot);
        }
        let mut payload = channel_message_payload(text, &[])?;
        payload.ext.embeds = rich.embeds;
        payload.ext.components = rich.components;
        payload.ext.thread = thread.map(Some);
        payload
            .validate_shape()
            .map_err(|_| ScopedRoomError::InvalidBotMessage)?;
        self.author_message(
            device, room_id, channel_id, text, payload, reply_to, None, now_ms, true, None,
        )
    }

    /// Authors one `MESSAGE_CREATED` carrying `payload` whose plain display
    /// text is `text`, shared by [`Self::author_text`] and
    /// [`Self::send_gif`]. `enforce_word_filter` is false only for a GIF,
    /// whose `GIF` text is protocol fallback, not the author's words. A poll
    /// draft commits its definition with the message.
    #[allow(clippy::too_many_arguments)]
    fn author_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        payload: ChannelMessagePayload,
        reply_to: Option<RoomOperationId>,
        completes: Option<hub_store::PendingSendRequest>,
        now_ms: u64,
        enforce_word_filter: bool,
        poll: Option<&polls::PollDraft>,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.pay_due_rotation_before_lock(device, room_id, channel_id, now_ms);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        let reply_to = reply_to
            .map(|target| self.require_reply_target(room_id, channel_id, target))
            .transpose()?;
        require_text_channel(&context_state, channel_id)?;
        // docs/design/threads.md: a thread's message goes only where the
        // thread takes it; a forum's top level holds posts alone.
        match payload.ext.thread {
            Some(Some(anchor)) => {
                self.require_thread_writable(&context_state, account_id, channel_id, anchor)?;
            }
            Some(None) => {
                if !context_state
                    .channel_permissions(account_id, channel_id)
                    .is_some_and(|mask| {
                        mask.contains(hub_core::room_permissions::RoomPermissions::CREATE_THREADS)
                    })
                {
                    return Err(ScopedRoomError::Rejected(
                        ScopedRejectReason::ThreadPermissionDenied,
                    ));
                }
            }
            None if context_state.channel_type(channel_id) == Some(RoomChannelType::FORUM) => {
                return Err(ScopedRoomError::ThreadNotFound);
            }
            None => {}
        }
        let thread_anchor = payload.ext.thread.flatten();
        let expressions_channel = context_state
            .channel(channel_id)
            .is_some_and(|channel| channel.expressions);
        if expressions_channel
            && !context_state.permission_of(account_id).is_some_and(|mask| {
                mask.contains(hub_core::room_permissions::RoomPermissions::MANAGE_EXPRESSIONS)
            })
        {
            return Err(ScopedRoomError::ExpressionsPermission {
                room_id,
                account_id,
            });
        }
        let membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        // P-MODERATION-SCALE: never signed earlier than the lane's last
        // operation, nor sent when a pacing rule would leave it without
        // effect.
        // #37: after the channel's newest message, then the lane's own floor.
        let stamp = index::message_stamp(&self.app, room_id, channel_id, now_ms);
        let now_ms = self.lane_time(&context_state, writer, account_id, device, stamp)?;
        self.refuse_paced_send(&context_state, channel_id, account_id, membership, now_ms)?;
        // Test round 1, T34: an honest sender refuses what the word filter
        // blocks, before anything is signed; 6e E3: and what newcomer
        // probation forbids. A GIF's fallback text is never filtered; a poll's
        // options are judged with its text (external findings 5, B9).
        let judged = poll.map(|draft| draft.judged_text(text));
        let judged_text = judged.as_deref().unwrap_or(text);
        if enforce_word_filter {
            let refs = valid_text_refs(text, &payload.ext);
            self.refuse_blocked_text(&context_state, judged_text, &refs)?;
        }
        self.anchor_lane(
            device,
            &local_authority,
            &context_state,
            LaneChainId {
                channel_id,
                account_id,
                membership,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            now_ms,
        )?;
        self.refuse_newcomer_text(room_id, judged_text, || {
            self.authoring_newcomer_until(device, writer, now_ms)
        })?;
        let epoch = context_state.channel_key_epoch(channel_id).ok_or(
            ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            },
        )?;
        let epoch_id = epoch.epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut message_nonce = [0_u8; 32];
        entropy.fill(&mut message_nonce)?;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let message_id_body = RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: message_nonce,
        };
        let message_id = derive_room_scoped_message_id(&message_id_body)?;
        let object_identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: ChannelObjectKind::MESSAGE_REVISION,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: Some(message_id_body),
        };
        let body = ChannelMessageBody { payload, reply_to };
        let payload_bytes = body.encode()?;
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &object_identity,
            &payload_bytes,
            &mut entropy,
        )?;

        let publication = ChannelObjectPublication {
            ext: Default::default(),
            version: WireVersion::new(),
            kind: ChannelPublicationKind::MESSAGE_CREATED,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: None,
            epoch_id,
        };
        let authority = authoring::writer_authority(room_id, channel_id, membership)?;
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        // ADR 0055 plan slice S46d: judged by its lane position in the
        // content index, never by a fold of the channel's content.
        index::require_content(&self.app, room_id, &signed)?;
        // A poll's definition commits with its message.
        let own_poll = poll
            .map(|draft| {
                let poll_membership = context_state.membership(account_id).ok_or(
                    ScopedRoomError::NotSpaceMember {
                        room_id,
                        account_id,
                    },
                )?;
                self.own_definition(
                    device,
                    room_id,
                    channel_id,
                    account_id,
                    poll_membership,
                    operation_id,
                    &epoch_key,
                    draft,
                )
            })
            .transpose()?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let object = RoomScopedAdmissionObject {
            commitment: encrypted.commitment.clone(),
            ciphertext: encrypted.ciphertext.clone(),
        };
        // ADR 0055 plan slice S18: a new message changes this channel's own
        // message list and unread state. MC3 F1-d: it changes nothing the
        // Space scope stands for (members, roles, moderation, channels), so
        // it names the channel alone; a reader refreshes the channel list's
        // unread counts on the channel's own scope.
        self.commit_operations_inner(
            room_id,
            vec![signed],
            vec![object],
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
            None,
            completes.map(|request| {
                (
                    request,
                    hub_store::SendReceipt::Space {
                        room_id,
                        channel_id,
                        message_id,
                        operation_id,
                    },
                )
            }),
            None,
            own_poll,
        )?;
        if let Some(anchor) = thread_anchor {
            self.note_thread_sent(room_id, anchor, now_ms, operation_id);
        }

        Ok(ScopedMessageSent {
            message_id,
            operation_id,
        })
    }

    /// docs/design/threads.md: the first message of a thread with no anchor
    /// message, whose own id the thread then takes: a channel message marked
    /// as the start of its own thread.
    pub(super) fn author_thread_root(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let local_account = self.local_account_authority(room_id)?.account_id();
        let context_state = governance::state(&self.app, room_id)?;
        let (text, refs) =
            text_refs::author_text_refs(&context_state, local_account, channel_id, text, refs);
        let mut payload = channel_message_payload(&text, &refs)?;
        payload.ext.thread = Some(None);
        self.author_message(
            device, room_id, channel_id, &text, payload, None, None, now_ms, true, None,
        )
    }

    /// Replaces a message's text (ADR 0055 plan slice S21): frames `text` as
    /// a fresh [`ChannelMessagePayload`] -- carrying on the attachments and
    /// reply the message shows, its create's, since an edit changes the text
    /// only ([`Self::shown_message_body`]) -- and encrypts it as a fresh channel
    /// object under the channel's *current* epoch key, exactly
    /// [`Self::send_text`] does for a brand-new message -- including that
    /// same method's own [`channel_message_payload`] text-bound check,
    /// before anything here is signed -- and authors a `MESSAGE` operation
    /// carrying a `MESSAGE_EDITED` publication -- bound to
    /// `create_operation_id`, the message's original `MESSAGE_CREATED` -- in
    /// the caller's own writer lane. The new object's identity carries a
    /// fresh `object_nonce` (drawn here, same as `send_text`'s own), so its
    /// derived content key
    /// ([`hub_crypto::derive_channel_message_key`]) is independent of the
    /// original's: no crypto changes for an edit, only admission does. Like
    /// `send_text`, it first runs the send path's rotation hook
    /// ([`Self::refresh_channel_epoch`]) and binds the epoch it encrypts
    /// under, which after a rotation is not the original's (ADR 0055 plan
    /// slice S32).
    ///
    /// **Why a non-author's edit is refused, and by what.** This method
    /// does not itself check whether the caller is `create_operation_id`'s
    /// original author -- it authors the best-effort candidate a caller
    /// with local access could construct, and lets the content index decide
    /// (`index::require_content`, ADR 0055 plan slice S46d), which checks an
    /// edit against its create exactly as the fold's
    /// `authorize_message_edited` does. Concretely: the new
    /// object's message identity below is rebuilt from `original_message`'s
    /// own `room_id`/`channel_id`/`nonce`, but always states *this call's
    /// own* account as its `author_account_id` --
    /// `hub_core::channel_object::ChannelObjectIdentity::validate_shape`'s
    /// own `message.author_account_id == self.author_account_id` rule
    /// allows nothing else to even encode, since this object is genuinely
    /// authored and encrypted under the caller's own writer lane. When the
    /// caller genuinely is the original author, this reconstructs the
    /// identical identity the create itself carries, and the edit is
    /// admitted; when it is not, the rebuilt identity is shape-valid for
    /// the caller but does not match the create's own -- and
    /// `hub_core::channel_publication::validate_channel_message_edit_context`'s
    /// exact-identity check refuses it with
    /// [`hub_room::ScopedRejectReason::InvalidMessageEditContext`] before
    /// the explicit author check is ever reached (see the fold's
    /// `authorize_message_edited` doc comment, and the S21a report, for why
    /// that later check is not reachable on honest wire data at all).
    ///
    /// Fails with [`ScopedRoomError::MessageNotFound`] if the content index
    /// shows no `MESSAGE_CREATED` for `create_operation_id` in this channel
    /// ([`Self::indexed_message`]) -- see that variant's own doc for why
    /// this is a permanent local refusal, never the reducer's `Pending` --
    /// and with [`ScopedRoomError::MessageAlreadyDeleted`] if a tombstone
    /// with effect deletes the message: an edit of it would be stored (ADR
    /// 0055 plan slice S28b), so refusing it is this method's own job.
    #[allow(clippy::too_many_arguments)]
    pub fn edit_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        text: &str,
        refs: &[TextRef],
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.edit_message(
            device,
            room_id,
            channel_id,
            create_operation_id,
            text,
            refs,
            None,
            now_ms,
        )
    }

    /// Edits a bot's own message `create_operation_id` in `channel_id` of `room_id`: its text
    /// and its embeds and components, which replace the ones it showed (`None` in `rich`
    /// removes them); everyone sees the new revision through the normal edit path. Refused as
    /// [`Self::edit_text`] refuses an edit, and for an account that does not declare itself
    /// automated ([`ScopedRoomError::NotABot`]).
    #[allow(clippy::too_many_arguments)]
    pub fn edit_bot_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        text: &str,
        rich: ScopedBotRich,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        if !member_profiles::local_automated(&self.app, self.local_account_id()?) {
            return Err(ScopedRoomError::NotABot);
        }
        self.edit_message(
            device,
            room_id,
            channel_id,
            create_operation_id,
            text,
            &[],
            Some(rich),
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn edit_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        text: &str,
        refs: &[TextRef],
        rich: Option<ScopedBotRich>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.pay_due_rotation_before_lock(device, room_id, channel_id, now_ms);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        require_text_channel(&context_state, channel_id)?;
        let membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        // #220: the edit's own references replace the message's, made as a
        // new message's are.
        let (text, refs) =
            text_refs::author_text_refs(&context_state, account_id, channel_id, text, refs);
        let text = text.as_str();
        // Test round 1, T34: an edit is refused as a new message would be, before anything
        // is signed; Space flood #1: and paced as one.
        self.refuse_paced_edit(&context_state, channel_id, account_id, now_ms)?;
        self.refuse_blocked_text(&context_state, text, &refs)?;
        self.anchor_lane(
            device,
            &local_authority,
            &context_state,
            LaneChainId {
                channel_id,
                account_id,
                membership,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            now_ms,
        )?;
        let epoch = context_state.channel_key_epoch(channel_id).ok_or(
            ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            },
        )?;
        let epoch_id = epoch.epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;

        let original = self
            .indexed_message(room_id, channel_id, create_operation_id)?
            .ok_or(ScopedRoomError::MessageNotFound {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            })?;
        if original.deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            });
        }
        self.refuse_newcomer_text(room_id, text, || {
            index::moderation::newcomer_until_for_create(&self.app, room_id, create_operation_id)
        })?;
        let original_message = original.identity;

        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let message_id_body = RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id: original_message.room_id,
            channel_id: original_message.channel_id,
            author_account_id: account_id,
            nonce: original_message.nonce,
        };
        let object_identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: ChannelObjectKind::MESSAGE_REVISION,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: Some(message_id_body),
        };
        let shown = self.shown_message_body(device, room_id, channel_id, create_operation_id)?;
        if shown
            .as_ref()
            .is_some_and(|body| body.payload.ext.poll.is_some())
        {
            return Err(ScopedRoomError::PollMessageNotEditable {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            });
        }
        let mut body = edited_body(channel_message_payload(text, &refs)?, shown);
        if let Some(rich) = rich {
            body.payload.ext.embeds = rich.embeds;
            body.payload.ext.components = rich.components;
            body.payload
                .validate_shape()
                .map_err(|_| ScopedRoomError::InvalidBotMessage)?;
        }
        let payload_bytes = body.encode()?;
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &object_identity,
            &payload_bytes,
            &mut entropy,
        )?;

        let publication = ChannelObjectPublication {
            ext: Default::default(),
            version: WireVersion::new(),
            kind: ChannelPublicationKind::MESSAGE_EDITED,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: Some(create_operation_id),
            epoch_id,
        };
        let authority = authoring::writer_authority(room_id, channel_id, membership)?;
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        index::require_content(&self.app, room_id, &signed)?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let object = RoomScopedAdmissionObject {
            commitment: encrypted.commitment.clone(),
            ciphertext: encrypted.ciphertext.clone(),
        };
        let message_id = derive_room_scoped_message_id(&message_id_body)?;
        // ADR 0055 plan slice S18: an edit changes this channel's own
        // message list exactly like a new message does -- the one scope
        // `send_text` publishes for the same reason (MC3 F1-d).
        self.commit_one(
            room_id,
            signed,
            vec![object],
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        )?;

        Ok(ScopedMessageSent {
            message_id,
            operation_id,
        })
    }

    /// Deletes a message (ADR 0055 plan slice S21): authors a `MODERATION`
    /// operation carrying a [`ChannelMessageTombstone`] for
    /// `create_operation_id`, in the *acting* device's own writer lane --
    /// never the message author's, when they differ (see
    /// `hub_room::scoped_space::authorize_moderation`'s own doc comment for
    /// why a moderator's delete is written through their own chain, not
    /// the victim's). Opens that lane first if it is not already open
    /// ([`Self::ensure_writer_lane`], idempotent): unlike [`Self::send_text`]/
    /// [`Self::edit_text`], whose every caller already has a message of
    /// their own in this channel (so their lane is necessarily open
    /// already), a deleting actor need never have sent anything here at
    /// all -- the owner exercising `DELETE_OTHERS_MESSAGES` on a member's
    /// message, say -- so this method is self-sufficient about it rather
    /// than requiring a caller to remember the extra step. Called before
    /// this method's own room lock is taken (see the room lock's own
    /// non-reentrant `std::sync::Mutex`), exactly as calling it as a
    /// separate, preceding step would look from the outside.
    ///
    /// Every refusal is decided before the lane is opened, from the Space
    /// and channel governance and the content index (ADR 0055 plan slice
    /// S46d), so a refused delete writes nothing: a device whose account is
    /// no member, a deleted channel or Space, a voice channel
    /// ([`ScopedRoomError::Rejected`] with `VoiceChannelContent`, plan
    /// milestone M12), an account that does not read the channel
    /// ([`ScopedRoomError::NoChannelAccess`]), a message the index does not
    /// show ([`ScopedRoomError::MessageNotFound`]) or shows deleted
    /// ([`ScopedRoomError::MessageAlreadyDeleted`]), under the same
    /// conditions, and for the same reasons, [`Self::edit_text`]'s own doc
    /// explains -- a second tombstone would be stored (ADR 0055 plan slice
    /// S28b) -- and another account's message without
    /// `delete_others_messages` at the tombstone's lane position
    /// ([`ScopedRoomError::Rejected`] with `MessageDeletePermissionDenied`),
    /// the verdict `index::require_content` still has the last word on.
    /// Returns the tombstone's own operation id.
    pub fn delete_message(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.settle_permissions(room_id, PermissionTarget::Channel(channel_id))?;
        let original_message =
            self.delete_target(device, room_id, channel_id, create_operation_id, now_ms)?;
        self.ensure_writer_lane(device, room_id, channel_id, now_ms)?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        let membership = context_state
            .channel_lane_basis(channel_id, account_id)
            .ok_or(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            })?;

        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        if self
            .indexed_message(room_id, channel_id, create_operation_id)?
            .is_some_and(|message| message.deleted)
        {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            });
        }

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let tombstone = ChannelMessageTombstone {
            ext: Default::default(),
            version: WireVersion::new(),
            message: original_message,
            original_create_operation_id: create_operation_id,
        };
        let authority = authoring::writer_authority(room_id, channel_id, membership)?;
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::MODERATION,
            operation_body: BoundedBytes::new(encode_canonical_body(&tombstone)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        #[cfg(test)]
        let checked = !test_support::SKIP_AUTHORING_CHECK.with(std::cell::Cell::get);
        #[cfg(not(test))]
        let checked = true;
        if checked {
            index::require_content(&self.app, room_id, &signed)?;
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: a delete changes this channel's own
        // message list exactly like a new message or edit does -- the one
        // scope `send_text`/`edit_text` publish for the same reason (MC3
        // F1-d); a pinned message's deletion changes the channel list's
        // pinned count, which the same scope refreshes.
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        )?;

        Ok(operation_id)
    }

    /// The message [`Self::delete_message`] would delete, checked before
    /// anything is written against the Space and channel governance and
    /// the content index (ADR 0055 plan slice S46d): every refusal that
    /// method's doc lists, the verdict at the tombstone's lane position
    /// included, which `index::require_content` still has the last word
    /// on.
    fn delete_target(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomScopedMessageIdBody, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_text_channel(&state, channel_id)?;
        let Some(membership) = state.channel_lane_basis(channel_id, account_id) else {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        };
        let message = self
            .indexed_message(room_id, channel_id, create_operation_id)?
            .ok_or(ScopedRoomError::MessageNotFound {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            })?;
        if message.deleted {
            return Err(ScopedRoomError::MessageAlreadyDeleted {
                room_id,
                channel_id,
                operation_id: create_operation_id,
            });
        }
        if message.author_account_id != account_id {
            // Test round 1, GIFs, design decision 7.2: inside the hidden
            // expressions channel a `MANAGE_EXPRESSIONS` holder removes any
            // pack item, without the ordinary `delete_others_messages` bit.
            let expressions_manager = state
                .channel(channel_id)
                .is_some_and(|channel| channel.expressions)
                && state.permission_of(account_id).is_some_and(|mask| {
                    mask.contains(hub_core::room_permissions::RoomPermissions::MANAGE_EXPRESSIONS)
                });
            if !expressions_manager {
                // Where the tombstone would lie: this device's next position in
                // its lane, standing as the fold would judge it.
                let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
                let (author_seq, _) = authoring::next_author_step(
                    self.app.store(),
                    writer,
                    account_id,
                    device.device_id(),
                    device.generation(),
                )?;
                let lane = LaneChainId {
                    channel_id,
                    account_id,
                    membership,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                };
                // The lane was anchored at this device's governance just now
                // (`Self::ensure_writer_lane`), so the position's anchor holds
                // every loss of the lane this device holds; the content index
                // has the last word (`index::require_content`).
                let anchors = hub_room::ChainAnchors {
                    anchored_from: Some(author_seq),
                    holds_from: hub_room::lane_losses(&*state, &lane)
                        .into_iter()
                        .map(|loss| (loss, author_seq))
                        .collect(),
                    signed_after: Default::default(),
                };
                // ADR 0066: judged at the time it is about to be signed, so
                // a grant made since a loss reaches it.
                let position = hub_room::LanePosition {
                    created_at_ms: Some(now_ms),
                    ..lane.at(author_seq)
                };
                let standing = hub_room::lane_standing_at(&*state, &anchors, &position);
                match standing.verdict(ContentNeed::ModDelete) {
                    ScopedAuthorization::Admit => {}
                    ScopedAuthorization::Pending { missing } => {
                        return Err(ScopedRoomError::Pending {
                            missing: missing.len(),
                        });
                    }
                    ScopedAuthorization::NoEffect(reason) | ScopedAuthorization::Reject(reason) => {
                        return Err(ScopedRoomError::Rejected(*reason));
                    }
                }
            }
        }
        Ok(message.identity)
    }

    /// Registers an accepted account authority (governance closure plus
    /// current manifest) another account has already assembled, so this
    /// store can admit that account's operations and resolve its current
    /// devices for key-grant recipients. Substitutes, for this slice, the
    /// still-deferred G11 authority exchange (S8-S11); see the module and
    /// [`registry`] docs.
    pub fn register_account_authority(&self, authority: Arc<AcceptedRoomAccountAuthority>) {
        self.app.scoped_room_runtime.register(authority);
    }

    /// This process's own accepted account authority for `room_id`,
    /// assembled from its complete local governance and current manifest --
    /// served by the authority cache (ADR 0055 plan slice P3,
    /// [`authority_cache`]) while the local governance frontier is unchanged,
    /// else built afresh. Exposed so a peer app (in this slice's tests,
    /// another `HubApp` instance) can obtain it and pass it to the peer's own
    /// `register_account_authority`.
    pub fn local_account_authority(
        &self,
        room_id: RoomId,
    ) -> Result<Arc<AcceptedRoomAccountAuthority>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let stamp = self.app.store().local_account_authority_stamp(account_id)?;
        let cache = self.app.scoped_room_runtime.authority_cache();
        // NW-16: a stranger's handshake names any room id it likes; the local authority is
        // kept only for a room whose governance this device holds.
        let keep = self.app.scoped_room_runtime.governances().holds(room_id);
        let authority = cache.resolve(room_id, account_id, stamp, keep, || {
            self.build_local_account_authority(room_id, account_id)
                .map(Some)
        })?;
        authority.ok_or(ScopedRoomError::AccountAuthorityUnavailable)
    }

    /// [`Self::local_account_authority`] built from the store: the local
    /// account's whole governance closure, validated, and the manifest
    /// commitment it reduces to.
    fn build_local_account_authority(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<AcceptedRoomAccountAuthority, ScopedRoomError> {
        let store = self.app.store();
        let repository = store.governance();
        let first = repository.load_page(account_id, None, GOVERNANCE_PAGE_SIZE)?;
        let frontier = first.frontier.clone();
        let mut operations = first.operations;
        let mut cursor = first.next_operation_id;
        while let Some(after) = cursor {
            let page = repository.load_continuation_page(
                account_id,
                after,
                &frontier,
                GOVERNANCE_PAGE_SIZE,
            )?;
            operations.extend(page.operations);
            cursor = page.next_operation_id;
        }
        let governance = hub_viewbase::validate_complete_governance(account_id, &operations)
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let manifest = governance
            .reduction()
            .manifest
            .clone()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)
                .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let historical = hub_viewbase::historical_manifests(&governance, &operations);
        accepted_authority_with_history(room_id, account_id, commitment, operations, historical)
    }

    /// Moves already-signed scoped operations (plus any channel objects they
    /// need) into this store, delegating the full inbound admission
    /// pipeline (ADR 0055 plan slice S10: integrity, historical signature,
    /// direct dependencies, S3 authorization, one atomic commit) to
    /// [`Self::admit_batch`]. `Pending` operations (missing evidence, or an
    /// unregistered author authority) join the room's bounded pending
    /// buffer and are retried on this and every later call, including one
    /// supplying no new operations; `Reject`ed operations are dropped
    /// permanently and reported. A sealed channel epoch key travels as an
    /// ordinary writer-lane `KEYS_SEALED` operation (ADR 0055 plan slice
    /// S46a), so it follows exactly this same pending/rejected treatment --
    /// there is no separate detached grant that this call resolves or
    /// silently drops on its own.
    pub fn import_operations(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        self.admit_batch(room_id, operations, objects)
    }

    /// Resolves this device's own usable key for `epoch_id` in `channel_id`
    /// (ADR 0055 decision 20): the process-local cache
    /// (`registry::ScopedRoomRuntime::cached_channel_epoch_key`) if this
    /// process has already opened it this run, else a compact grant sealed to
    /// this device by a writer-lane `KEYS_SEALED` (P-KEY-BUNDLE D4) or a
    /// key bundle, opened fresh with [`hub_crypto::open_compact_key_grant`]
    /// and cached for the rest of this process's lifetime. Of the grants sealed
    /// to this device that count -- their seal has effect and so does their
    /// recipient incarnation (`index::counted_key_grants`) -- each is opened
    /// in operation-id order and the first whose key matches the epoch
    /// announcement's commitment is kept (`derived`'s
    /// `open_sealed_epoch_key`): a grant that does not open, or opens to any
    /// other key, is skipped and never used.
    ///
    /// `Ok(None)` -- never an error -- means no such grant is available
    /// locally yet, or the epoch is not one of the channel's, so every caller here treats
    /// that exactly like a missing per-message key grant used to:
    /// [`Self::send_text`] and [`Self::messages`] surface it as
    /// `ChannelEpochKeyUnavailable`/`KeyPending` rather than failing outright.
    ///
    /// This device's own opened key material is never durably stored raw:
    /// `hub_crypto::ChannelEpochKey` exposes no public accessor for its own
    /// bytes (by design -- see that type's doc comment -- every other
    /// secret key type in `hub-crypto` keeps the same boundary), so this
    /// crate has no way to persist it outside the process-local cache
    /// above. Re-deriving the key from this device's own signed, durable
    /// self-grant on first use after a restart avoids ever needing to.
    fn resolve_channel_epoch_key(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_device: &DeviceKeyBundle,
        epoch_id: ChannelKeyEpochId,
    ) -> Result<Option<Arc<ChannelEpochKey>>, ScopedRoomError> {
        // An old plaintext cache cannot bless a Pending/ineffective Root.
        let state = governance::state(&self.app, room_id)?;
        let Some(epoch) = readable_epoch(&self.app, &state, channel_id, epoch_id)? else {
            return Ok(None);
        };
        if let Some(cached) = self
            .app
            .scoped_room_runtime
            .cached_channel_epoch_key(epoch_id)
        {
            return Ok(Some(cached));
        }
        let Some(epoch_key) = self.open_sealed_epoch_key(local_device, &state, &epoch)? else {
            return Ok(None);
        };
        Ok(Some(
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, epoch_key),
        ))
    }

    /// Held actor read uses this exact Arc on cache misses too. The bounded
    /// prepared-grant helper is a separate prerequisite before Mirror activation.
    fn resolve_channel_epoch_key_in_state(
        &self,
        channel_id: RoomChannelId,
        local_device: &DeviceKeyBundle,
        epoch_id: ChannelKeyEpochId,
        state: &Arc<GovernanceState>,
    ) -> Result<Option<Arc<ChannelEpochKey>>, ScopedRoomError> {
        let Some(epoch) = state.channel_key_epoch_by_id(channel_id, epoch_id).cloned() else {
            return Ok(None);
        };
        if let Some(cached) = self
            .app
            .scoped_room_runtime
            .cached_channel_epoch_key(epoch_id)
        {
            return Ok(Some(cached));
        }
        let Some(key) = self.open_sealed_epoch_key(local_device, state, &epoch)? else {
            return Ok(None);
        };
        Ok(Some(
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, key),
        ))
    }

    /// `channel_id`'s current epoch id, from this device's own governance
    /// alone -- no device key material needed, since a `CHANNEL_KEY_EPOCH`
    /// announcement's id reads the same for every member regardless of who
    /// can open any grant for it (only [`Self::resolve_channel_epoch_key`]
    /// needs a device). Test-only: since ADR 0055 plan slice S27b2 no
    /// production path needs the id apart from the state it is read from.
    /// `Ok(None)` for a channel with no epoch admitted yet.
    #[cfg(test)]
    pub(super) fn channel_current_epoch_id(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Option<ChannelKeyEpochId>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(state
            .channel_key_epoch(channel_id)
            .map(|current_epoch| current_epoch.epoch_id))
    }

    /// `peer_account_id`'s own current devices' stable Iroh endpoint
    /// identities for `room_id`, from [`Self::resolve_authority`]. `pub(super)`
    /// so [`session_runtime::ScopedRoomSessionRuntime`] can resolve a peer
    /// member to dial without depending on the legacy room lifecycle
    /// directory (`sync::room_lifecycle_directory`/`sync::room_provider`),
    /// which models the older, unscoped room's own authority/provider routes
    /// and does not apply here -- see that module's own doc comment for why
    /// a scoped room resolves endpoints this way instead: once this device
    /// holds any accepted authority for the peer's account (durably, from a
    /// completed S11a handshake for *any* room, or from a contact/friend
    /// relationship that already populated the same peer-governance/manifest
    /// stores; or, for a test, the process-local registry), every one of its
    /// current devices' own claimed `iroh_endpoint_id` is already sitting in
    /// its manifest, with no separate route/hint lookup required. Empty
    /// (never an error) when this device does not yet have the peer's
    /// authority at all -- the same "not yet known" treatment
    /// [`Self::resolve_channel_epoch_key`] gives a still-unresolved grantor
    /// authority; the caller records that and retries later rather than
    /// treating it as a failure.
    pub(super) fn peer_active_endpoint_ids(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> Result<Vec<IrohEndpointId>, ScopedRoomError> {
        Ok(self
            .peer_active_devices(room_id, peer_account_id)?
            .into_iter()
            .map(|(_, endpoint_id)| endpoint_id)
            .collect())
    }

    /// Stickers: the endpoints in Space `room_id` that may hold a public
    /// sticker pack: the active devices of `accounts` (its author, the
    /// sender), then up to `connected_limit` members this device is
    /// connected to now. Known peers only; nothing is discovered or asked.
    pub(crate) fn sticker_pack_room_endpoints(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
        connected_limit: usize,
    ) -> Vec<IrohEndpointId> {
        let mut endpoints = Vec::new();
        for account in accounts {
            if let Ok(devices) = self.peer_active_devices(room_id, *account) {
                endpoints.extend(devices.into_iter().map(|(_, endpoint)| endpoint));
            }
        }
        let mut connected = 0;
        for (room, _, endpoint) in self
            .app
            .scoped_room_runtime
            .voice_presence()
            .connected_identity_candidates(256)
        {
            if connected >= connected_limit {
                break;
            }
            if room == room_id && !endpoints.contains(&endpoint) {
                endpoints.push(endpoint);
                connected += 1;
            }
        }
        endpoints.dedup();
        endpoints
    }

    /// The signing key of `account_id`'s active device `device_id` at
    /// `generation`, in the current manifest of the authority this Space
    /// accepted for that account; `None` when it lists no such device.
    pub(crate) fn member_device_signing_key(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<hub_core::wire::Ed25519PublicKey> {
        let authority = self.resolve_authority(room_id, account_id).ok()?;
        authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
            .map(|entry| entry.signing_public_key)
    }

    /// Whether `account` is a current member of `room_id` on this device's
    /// own synced copy.
    pub fn is_member(&self, room_id: RoomId, account: AccountId) -> Result<bool, ScopedRoomError> {
        let state = governance::committed_state(&self.app, room_id)?;
        Ok(state.is_member(account))
    }

    /// Whether `account` is a current member of `room_id` holding the
    /// room's invite right (the Space's `INVITE`, which every group's
    /// add-member permission is): the "Add a bot" check, fail closed on a
    /// state this device cannot read.
    pub(crate) fn member_can_invite(
        &self,
        room_id: RoomId,
        account: AccountId,
    ) -> Result<bool, ScopedRoomError> {
        let state = governance::committed_state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, self.local_account_id()?)?;
        Ok(state.is_member(account)
            && state.permission_of(account).is_some_and(|permissions| {
                permissions.contains(RoomPermissions::INVITE)
                    || permissions.contains(RoomPermissions::MANAGE_SPACE)
            }))
    }

    /// Verifies one "Add a bot" request against this device's own synced
    /// copy of `room_id`, after the bot joined with the request's invite:
    /// the request passes [`crate::precheck_bot_add_request`], the invite is
    /// one this copy holds and it targets the local bot, the requester is a
    /// current member holding the invite right (`NotAllowed` otherwise), and
    /// the request's device is one of the requester's current devices there
    /// with the key it names (`Unverified` otherwise). Any missing fact
    /// refuses: fail closed.
    pub fn verify_bot_add_request(
        &self,
        room_id: RoomId,
        request: &hub_core::bot_add::BotAddRequest,
        resolved_invite: &str,
    ) -> Result<Result<(), hub_core::bot_add::BotAddOutcome>, ScopedRoomError> {
        use hub_core::bot_add::BotAddOutcome;
        let unsigned = &request.unsigned;
        if unsigned.room_id != room_id {
            return Ok(Err(BotAddOutcome::Invalid));
        }
        let invite_operation_id =
            match crate::precheck_bot_add_request_explained(request, resolved_invite) {
                Ok(id) => id,
                Err((refusal, _)) => return Ok(Err(refusal)),
            };
        let local = self.local_account_id()?;
        if unsigned.bot != local {
            return Ok(Err(BotAddOutcome::Invalid));
        }
        let state = governance::committed_state(&self.app, room_id)?;
        let Some(invite) = state.invite(invite_operation_id) else {
            return Ok(Err(BotAddOutcome::NotAllowed));
        };
        if invite.target_account_id != local {
            return Ok(Err(BotAddOutcome::Invalid));
        }
        if !self.member_can_invite(room_id, unsigned.requester)? {
            return Ok(Err(BotAddOutcome::NotAllowed));
        }
        let Some(key) = self.member_device_signing_key(
            room_id,
            unsigned.requester,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        ) else {
            return Ok(Err(BotAddOutcome::Unverified));
        };
        if key != unsigned.requester_public_key
            || hub_crypto::verify_bot_add_request_signature(key, request).is_err()
        {
            return Ok(Err(BotAddOutcome::Unverified));
        }
        Ok(Ok(()))
    }

    /// [`Self::peer_active_endpoint_ids`] with each endpoint's device, in
    /// the manifest's order (SW-4b).
    pub(super) fn peer_active_devices(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> Result<Vec<(DeviceId, IrohEndpointId)>, ScopedRoomError> {
        let authority = match self.resolve_authority(room_id, peer_account_id) {
            Ok(authority) => authority,
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => return Ok(Vec::new()),
            Err(other) => return Err(other),
        };
        Ok(authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| (entry.device_id, entry.iroh_endpoint_id))
            .collect())
    }

    /// SW-4b: the devices of `account_id` that a fetch of content it
    /// authored asks one by one: `first` -- the device that uploaded it --
    /// when it is still active, then the account's other active devices.
    /// For a member, its manifest's devices in their order, empty when this
    /// device holds no authority for the account; for the local account,
    /// its other active devices ([`Self::sibling_devices`]), never this one:
    /// a device keeps one session with a sibling per Space, so the one that
    /// uploaded a file may be no sibling it is connected to. Bounded by the
    /// manifest's own device bound.
    pub(crate) fn content_author_devices(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        first: Option<DeviceId>,
    ) -> Result<ContentAuthorDevices, ScopedRoomError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let own_account = account_id == identity.account_id();
        let listed = if own_account {
            self.sibling_devices(room_id, identity.device_id(), identity.device_generation())?
        } else {
            self.peer_active_devices(room_id, account_id)?
        };
        let mut devices: Vec<DeviceId> =
            listed.into_iter().map(|(device_id, _)| device_id).collect();
        if let Some(first) = first
            && let Some(position) = devices.iter().position(|device_id| *device_id == first)
        {
            devices[..=position].rotate_right(1);
        }
        Ok(ContentAuthorDevices {
            own_account,
            devices,
        })
    }

    /// SW-4b: the device that authored the attachment origin
    /// `origin_operation_id`, when this device stores it: the one device
    /// certain to have held its ciphertext.
    pub(crate) fn attachment_origin_device(
        &self,
        origin_operation_id: RoomOperationId,
    ) -> Result<Option<DeviceId>, ScopedRoomError> {
        index::attachment_origin_device(self.app.store(), origin_operation_id)
    }

    /// Resolves `account_id`'s accepted authority for `room_id`: for the
    /// local account from its own governance; else durably, from the
    /// peer-governance/manifest stores a completed S11a session handshake
    /// persists (see [`Self::persist_peer_account_authority`]); else, only
    /// as a fallback for tests and any caller that has not gone through a
    /// real handshake, from the process-local registered cache (see
    /// [`Self::register_account_authority`]). A restart never loses a
    /// durably persisted peer authority, because the first two paths read
    /// straight from the durable store; the registry cache is process-local
    /// and does not survive one. The first two go through the authority
    /// cache (ADR 0055 plan slice P3, [`authority_cache`]), so an unchanged
    /// authority costs one small store read.
    fn resolve_authority(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Arc<AcceptedRoomAccountAuthority>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        if account_id == local_account_id {
            let authority = self.local_account_authority(room_id)?;
            self.app.scoped_room_runtime.note_removal_head(&authority);
            return Ok(authority);
        }
        let stored =
            match self.durable_peer_account_authority(room_id, local_account_id, account_id)? {
                Some(authority) => {
                    self.app.scoped_room_runtime.note_removal_head(&authority);
                    Some(authority)
                }
                None => self.app.scoped_room_runtime.registered(room_id, account_id),
            };
        // #183/#210: a catch-up's handed authority -- the handshake's, or one it fetched of its
        // peer and extended over the held one -- is judged by in place of the stored one only
        // when it holds all of it and more: a newer device verifies, a removal held is never
        // lost, and an equal one changes nothing.
        let handed = self
            .admission_peer_authorities
            .iter()
            .filter(|authority| {
                (authority.room_id(), authority.account_id()) == (room_id, account_id)
                    && stored.as_ref().is_none_or(|held| {
                        authority.extends(held)
                            && authority.governance_envelopes().len()
                                > held.governance_envelopes().len()
                    })
            })
            .max_by_key(|authority| authority.governance_envelopes().len())
            .map(Arc::clone);
        handed
            .or(stored)
            .ok_or(ScopedRoomError::AuthorityUnavailable {
                room_id,
                account_id,
            })
    }

    /// `peer_account_id`'s accepted authority for `room_id` from the durable
    /// peer-governance closure and trusted manifest rows a prior
    /// [`Self::persist_peer_account_authority`] call wrote: the cached one
    /// while those rows are unchanged, else reassembled
    /// ([`Self::build_durable_peer_account_authority`]). Returns `Ok(None)`
    /// when no durable peer-governance snapshot exists yet for this pair, so
    /// the caller can fall back to the process-local registry.
    fn durable_peer_account_authority(
        &self,
        room_id: RoomId,
        local_account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<Arc<AcceptedRoomAccountAuthority>>, ScopedRoomError> {
        let stamp = self
            .app
            .store()
            .peer_account_authority_stamp(local_account_id, peer_account_id)?;
        if !stamp.has_governance() {
            return Ok(None);
        }
        let cache = self.app.scoped_room_runtime.authority_cache();
        cache.resolve(room_id, peer_account_id, stamp, true, || {
            self.build_durable_peer_account_authority(room_id, local_account_id, peer_account_id)
        })
    }

    /// Reassembles `peer_account_id`'s accepted authority for `room_id` from
    /// the durable peer-governance closure and trusted manifest rows, the
    /// same way [`Self::build_local_account_authority`] assembles the local
    /// account's own authority from durable governance. `Ok(None)` when no
    /// durable peer-governance snapshot exists for this pair.
    fn build_durable_peer_account_authority(
        &self,
        room_id: RoomId,
        local_account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<AcceptedRoomAccountAuthority>, ScopedRoomError> {
        let store = self.app.store();
        let Some(snapshot) = store
            .peer_governance()
            .snapshot(local_account_id, peer_account_id)?
        else {
            return Ok(None);
        };
        let governance =
            hub_viewbase::validate_complete_governance(peer_account_id, &snapshot.operations)
                .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let manifest = governance
            .reduction()
            .manifest
            .clone()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            &snapshot.operations,
        )
        .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        // ADR 0055 plan slice S37d: every manifest the peer's governance
        // history held, derived from the closure, then every trusted one
        // stored beside it, each once.
        let mut historical_manifests =
            hub_viewbase::historical_manifests(&governance, &snapshot.operations);
        let mut known: BTreeSet<ManifestId> = historical_manifests
            .iter()
            .map(|historical| historical.manifest_id)
            .collect();
        known.insert(manifest.manifest_id);
        let mut cursor = None;
        loop {
            let page = store.manifests().list_trusted_page(
                peer_account_id,
                cursor,
                hub_store::MAX_MANIFEST_PAGE_RECORDS,
            )?;
            for candidate in page.manifests {
                if known.insert(candidate.manifest_id) {
                    historical_manifests.push(candidate);
                }
            }
            cursor = page.next_manifest_id;
            if cursor.is_none() {
                break;
            }
        }
        historical_manifests.truncate(hub_viewbase::MAX_ROOM_AUTHORITY_HISTORICAL_MANIFESTS);
        accepted_authority_with_history(
            room_id,
            peer_account_id,
            commitment,
            snapshot.operations,
            historical_manifests,
        )
        .map(Some)
    }

    /// Persists a peer's validated [`AcceptedRoomAccountAuthority`] (from a
    /// completed S11a session handshake, `session::scoped_session_initiate`/
    /// `scoped_session_accept`) into the same durable stores contact and
    /// friendship code already uses for another account's governance: the
    /// peer-governance closure (`Store::peer_governance`) and every manifest
    /// the accepted authority's own `ManifestCatalog` validated -- current
    /// plus retained historical -- as trusted rows (`Store::manifests`).
    /// [`Self::resolve_authority`] reads this same durable state back, so a
    /// process restart does not lose a previously exchanged peer authority.
    /// Every cached authority of the peer is dropped afterwards, whether or
    /// not the writes all landed (ADR 0055 plan slice P3; the cache's stamps
    /// would see the change anyway, see [`authority_cache`]).
    ///
    /// The local account's own authority is never persisted here (ADR 0055
    /// plan slice S37d): a sibling device presents it at every handshake, but
    /// the store keeps the local account's governance apart from any peer's,
    /// and account sync is what brings it. An authority whose persisting
    /// changed what this device stores of it (its authority stamp) -- a
    /// device added or revoked, or an account learned for the first time --
    /// is announced to the sweep watchers and the session runtimes (plan
    /// slices S37e and S37d, [`registry::ScopedRoomRuntime::authority_changes`]).
    /// The comparison reads the stamps only, never the authority cache, so
    /// persisting leaves no entry of the peer cached.
    pub(super) fn persist_peer_account_authority(
        &self,
        authority: &AcceptedRoomAccountAuthority,
    ) -> Result<(), ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let peer_account_id = authority.account_id();
        if peer_account_id == local_account_id {
            return Ok(());
        }
        let store = self.app.store();
        let stamp_before = store.peer_account_authority_stamp(local_account_id, peer_account_id);
        let persisted = self.write_peer_account_authority(local_account_id, authority);
        self.app
            .scoped_room_runtime
            .authority_cache()
            .invalidate_account(peer_account_id);
        persisted?;
        let stamp_after = store.peer_account_authority_stamp(local_account_id, peer_account_id)?;
        let stamp_before = stamp_before.ok();
        if stamp_before.as_ref() != Some(&stamp_after) {
            self.app
                .scoped_room_runtime
                .authority_changes()
                .publish(peer_account_id);
        }
        // 0.0.1 test #66: the session moved governance this device already held -- a device
        // the peer added, or restored its account on -- so a contact's stored card and routes
        // are refreshed now, as a friend packet that moves it does, not at the next start.
        if stamp_before.is_some_and(|before| before.has_governance() && before != stamp_after) {
            tracing::info!(
                peer = ?peer_account_id,
                "scoped room: a member's account authority changed; refreshing its routes"
            );
            self.app
                .notify_network_route_peer_changed(local_account_id, peer_account_id);
        }
        Ok(())
    }

    /// The local account's other active devices (ADR 0055 plan slice S37d,
    /// decision 63), each with its dialable endpoint, by device id: the
    /// local account's current manifest without the device `device_id` at
    /// `generation`, this one.
    pub(super) fn sibling_devices(
        &self,
        room_id: RoomId,
        device_id: DeviceId,
        generation: u32,
    ) -> Result<Vec<(DeviceId, IrohEndpointId)>, ScopedRoomError> {
        let authority = self.local_account_authority(room_id)?;
        let mut siblings: Vec<(DeviceId, IrohEndpointId)> = authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|entry| entry.device_id != device_id || entry.device_generation != generation)
            .map(|entry| (entry.device_id, entry.iroh_endpoint_id))
            .collect();
        siblings.sort_unstable();
        Ok(siblings)
    }

    /// ADR 0055 plan slice S37d: whether `device_id` at `generation` is an
    /// active device of `account_id`'s current manifest, by the authority
    /// this device holds for the account in `room_id`; `None` when it holds
    /// none.
    pub(super) fn device_active(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
    ) -> Result<Option<bool>, ScopedRoomError> {
        match self.resolve_authority(room_id, account_id) {
            Ok(authority) => Ok(Some(
                authority
                    .current_manifest()
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| {
                        entry.device_id == device_id && entry.device_generation == generation
                    }),
            )),
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }

    /// R-SYNC-6: keeps a `Requester`'s or `Invitee`'s authority in memory only, so a handshake
    /// from an account the Space has not admitted writes nothing to the store; admitting it
    /// persists it ([`Self::persist_admitted_peer_authority`]).
    pub(super) fn hold_unadmitted_peer_authority(&self, authority: AcceptedRoomAccountAuthority) {
        self.app
            .scoped_room_runtime
            .hold_unadmitted(Arc::new(authority));
    }

    /// [`Self::hold_unadmitted_peer_authority`] for a `CatchUp` peer, in a book of its own.
    pub(super) fn hold_catch_up_peer_authority(&self, authority: AcceptedRoomAccountAuthority) {
        self.app
            .scoped_room_runtime
            .hold_catch_up_unadmitted(Arc::new(authority));
    }

    /// The one resolver and admission of one governance catch-up: verified, memory-only
    /// `authorities` -- the handshake's held one, and those the catch-up fetched of its peer --
    /// resolve their own accounts where nothing else does, and the admission keeps nothing it
    /// was handed pending. Ordinary use-case values and authority relay never consult them.
    pub(super) fn for_catch_up(
        &self,
        authorities: impl IntoIterator<Item = Arc<AcceptedRoomAccountAuthority>>,
    ) -> Self {
        Self {
            app: Arc::clone(&self.app),
            admission_peer_authorities: authorities.into_iter().collect(),
            catch_up: true,
        }
    }

    /// [`Self::admit_batch_with_arrival`] of what a catch-up from `peer` staged.
    pub(super) fn admit_catch_up(
        &self,
        room: RoomId,
        peer: AccountId,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> Result<admission::ScopedAdmissionReport, ScopedRoomError> {
        debug_assert!(self.catch_up);
        self.admit_batch_with_arrival(
            room,
            operations,
            Vec::new(),
            admission::ScopedArrival::Pulled { origin: Some(peer) },
        )
    }

    /// R-SYNC-6: persists the authority a `Requester` or `Invitee` handshake held for
    /// `peer_account_id` in `room_id`, as its join is admitted. Nothing when none is held: a
    /// peer whose authority is already stored, or one evicted from the book, which then fails
    /// admission and handshakes again.
    pub(super) fn persist_admitted_peer_authority(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> Result<(), ScopedRoomError> {
        match self
            .app
            .scoped_room_runtime
            .take_unadmitted(room_id, peer_account_id)
        {
            Some(authority) => self.persist_peer_account_authority(&authority),
            None => Ok(()),
        }
    }

    /// [`Self::persist_peer_account_authority`]'s writes.
    fn write_peer_account_authority(
        &self,
        local_account_id: AccountId,
        authority: &AcceptedRoomAccountAuthority,
    ) -> Result<(), ScopedRoomError> {
        let store = self.app.store();
        match merge_over_changes(|| {
            store.peer_governance().merge_verified_closure(
                local_account_id,
                authority.account_id(),
                authority.governance_envelopes(),
            )
        }) {
            Ok(_) => {}
            // R-SYNC-6: a closure past the per-peer room cap is not kept. The session goes on;
            // room features for this member degrade until its governance fits.
            Err(hub_store::PeerGovernanceStoreError::QuotaExceeded) => {
                tracing::warn!(
                    peer = ?authority.account_id(),
                    "scoped room: a member's account authority exceeds the room quota, not kept"
                );
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
        let catalog = authority.manifests();
        let manifest_ids = std::iter::once(authority.current_manifest().manifest_id).chain(
            authority
                .historical_manifests()
                .iter()
                .map(|manifest| manifest.manifest_id),
        );
        for manifest_id in manifest_ids {
            let validated = catalog
                .validated_manifest(manifest_id)
                .ok_or(ScopedRoomError::AccountAuthorityUnavailable)?;
            match store.manifests().put_trusted(&validated) {
                Ok(_) => {}
                // The stranger flood bounds (never-brick): a member's manifests past its share,
                // or past the store-wide stranger gate, are not kept. Like a closure past the
                // room cap, the session goes on and the next handshake brings them again.
                Err(
                    hub_store::ManifestStoreError::ManifestQuotaExceeded
                    | hub_store::ManifestStoreError::ManifestByteQuotaExceeded,
                ) => {
                    tracing::warn!(
                        peer = ?authority.account_id(),
                        "scoped room: a member's manifests exceed the stranger share, not kept"
                    );
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// `room_id`'s lock, which every writer of the room takes, paired with
    /// its governance (ADR 0055 plan slice S46m, `governance::RoomLock`).
    fn room_owner(&self, room_id: RoomId) -> Result<governance::RoomOwner, ScopedRoomError> {
        let lock = self
            .app
            .room_owners
            .owner(room_id)
            .map_err(|_| ScopedRoomError::RoomLockUnavailable)?;
        Ok(governance::room_owner(&self.app, room_id, lock))
    }

    /// OR-3: shows what `room_id` holds back as dated ahead of this
    /// device's clock and is due now (`index::release_due_held`), under the
    /// room's lock.
    pub(crate) fn release_due_content(&self, room_id: RoomId) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        index::release_due_held(&self.app, room_id)
    }

    /// OR-3: notes, for every room this device stores, the earliest time its
    /// index holds content back until, so a release runs once it is due --
    /// read once as the due-content task starts (`due_content`).
    pub(super) fn seed_due_content(&self) -> Result<(), ScopedRoomError> {
        for room_id in self.app.store().room_scoped_known_rooms()? {
            if let Some(created_at_ms) = index::next_due(self.app.store(), room_id)? {
                self.app
                    .scoped_room_runtime
                    .note_content_due(room_id, created_at_ms);
            }
        }
        Ok(())
    }

    /// Commits one freshly authored operation and its companion channel
    /// objects (a `MESSAGE`'s own ciphertext) in one atomic batch. Thin
    /// wrapper around [`Self::commit_operations`] for the (still by far the
    /// most common) single-operation case; see that method's own doc for
    /// everything else, including `invalidation_scopes`.
    fn commit_one(
        &self,
        room_id: RoomId,
        operation: SignedRoomScopedOperation,
        objects: Vec<RoomScopedAdmissionObject>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        invalidation_scopes: Vec<StateInvalidationScope>,
    ) -> Result<(), ScopedRoomError> {
        self.commit_operations(
            room_id,
            vec![operation],
            objects,
            authorities,
            invalidation_scopes,
        )
    }

    /// Commits every operation in `operations` -- in the given order, which
    /// must already be dependency order (each operation's own
    /// `previous_operation_id`/`causal_parents` naming only an earlier
    /// entry or something already durable) -- plus their companion channel
    /// objects, in one atomic [`RoomScopedAdmissionBatch`]. ADR 0055 plan
    /// slice S46a: a channel epoch announcement or access grant and the
    /// writer-lane `KEYS_SEALED` operation(s) that seal it, in its author's
    /// own lane of the channel
    /// ([`authoring::author_keys_sealed_operations`]), are committed together
    /// here -- there is no separate detached grant list on the batch.
    ///
    /// `invalidation_scopes` (ADR 0055 plan slice S18) is the exact
    /// `StateInvalidationScope` set this batch's own visible effect
    /// warrants -- each call site chooses it for itself (see that call
    /// site's own comment) rather than this method inferring one
    /// generically, because the same operation kind can mean different
    /// things to different queries (a channel's founding `CHANNEL_CREATED`
    /// and its immediately following `CHANNEL_KEY_EPOCH` announcement both
    /// commit through here, but only the former is anything a projection
    /// shows today). An empty vector -- a batch with no currently
    /// observable projection effect, such as an epoch announcement and its
    /// seals, or opening a writer lane -- publishes nothing at all, never an
    /// empty-scopes publisher error. `author_account_id` (below) is always
    /// the local account, read off the batch's first operation: this method
    /// only ever commits operations this device just signed, all by the
    /// same author, never one admitted from a peer -- that path is
    /// `admission::ScopedRoomUseCases::admit_batch`, which publishes for
    /// itself once its own commit lands. Publishing is best-effort exactly
    /// like every other `publish_state_invalidation` caller in this crate:
    /// a discarded error here -- nobody currently subscribed, or a
    /// publisher fault -- must never unwind a write that, by this point,
    /// has already committed. A caller with nothing to
    /// commit (`operations` empty) is a no-op: nothing is written and
    /// nothing is published.
    ///
    /// ADR 0055 plan slice S46m: the governance records among `operations`
    /// were signed and judged through the room's governance already
    /// (`governance::sign`), so they go in as they are, with the governance
    /// tables' rows in the same transaction; the content index plans their
    /// fallout against the governance before the first of them.
    ///
    /// ADR 0055 plan slice S46d: each operation is committed as the proof
    /// its signature verified under its author's authority in
    /// `authorities`, and the content index's rows go in the same
    /// transaction -- the rows of every writer-lane operation, the chain
    /// states and fallout its governance changes, its losses' snapshots --
    /// with the rest of that fallout applied right after
    /// (`index::drain`). A writer-lane operation the index would not store
    /// fails the commit before anything is written.
    fn commit_operations(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        invalidation_scopes: Vec<StateInvalidationScope>,
    ) -> Result<(), ScopedRoomError> {
        self.commit_operations_with_custody(
            room_id,
            operations,
            objects,
            authorities,
            invalidation_scopes,
            None,
        )
    }

    /// [`Self::commit_operations`] that also records `owed_rotation` in the
    /// same write (SEC-1): a loss batch records the rotation it skipped, so
    /// it is never split across two commits.
    fn commit_operations_with_owed_rotation(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        invalidation_scopes: Vec<StateInvalidationScope>,
        owed_rotation: OwedRotation,
    ) -> Result<(), ScopedRoomError> {
        self.commit_operations_inner(
            room_id,
            operations,
            Vec::new(),
            authorities,
            invalidation_scopes,
            None,
            None,
            Some(owed_rotation),
            None,
        )
    }

    /// [`Self::commit_operations`] for an off-lock rotation: the parts of
    /// the key bundles its listings pushed out are returned for the caller to
    /// delete once it no longer holds the room lock, instead of being deleted
    /// under it.
    fn commit_operations_keeping_stale_bundles(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
    ) -> Result<Vec<[u8; 32]>, ScopedRoomError> {
        self.commit_operations_writing(
            room_id,
            operations,
            Vec::new(),
            authorities,
            Vec::new(),
            None,
            None,
            None,
            None,
        )
    }

    fn commit_operations_with_custody(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        invalidation_scopes: Vec<StateInvalidationScope>,
        attachment_custody_at_ms: Option<u64>,
    ) -> Result<(), ScopedRoomError> {
        self.commit_operations_inner(
            room_id,
            operations,
            objects,
            authorities,
            invalidation_scopes,
            attachment_custody_at_ms,
            None,
            None,
            None,
        )
    }

    /// [`Self::commit_operations_with_custody`], completing the send request
    /// `completes` names with its receipt in the same write when given
    /// (FE-02, `hub_store::Store::commit_room_scoped_admission_completing_send`).
    /// The parts of key bundles its listings pushed out are deleted here.
    #[allow(clippy::too_many_arguments)]
    fn commit_operations_inner(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        invalidation_scopes: Vec<StateInvalidationScope>,
        attachment_custody_at_ms: Option<u64>,
        completes: Option<(hub_store::PendingSendRequest, hub_store::SendReceipt)>,
        owed_rotation: Option<OwedRotation>,
        own_poll: Option<poll_states::OwnDefinition>,
    ) -> Result<(), ScopedRoomError> {
        let stale = self.commit_operations_writing(
            room_id,
            operations,
            objects,
            authorities,
            invalidation_scopes,
            attachment_custody_at_ms,
            completes,
            owed_rotation,
            own_poll,
        )?;
        if let Err(error) = self.app.store().delete_room_scoped_key_bundle_parts(&stale) {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped commit: pushed-out bundle parts wait for the next open"
            );
        }
        Ok(())
    }

    /// The one commit of locally signed operations, returning the key bundles
    /// the listings it wrote pushed out ([`hub_store::KeyBundleListing`]):
    /// each staged bundle an announcement in `operations` names is listed in
    /// the same write as the announcement (`governance::take_bundle_listings`),
    /// so a commit that does not land lists nothing.
    #[allow(clippy::too_many_arguments)]
    fn commit_operations_writing(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        authorities: &BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>,
        mut invalidation_scopes: Vec<StateInvalidationScope>,
        attachment_custody_at_ms: Option<u64>,
        completes: Option<(hub_store::PendingSendRequest, hub_store::SendReceipt)>,
        owed_rotation: Option<OwedRotation>,
        own_poll: Option<poll_states::OwnDefinition>,
    ) -> Result<Vec<[u8; 32]>, ScopedRoomError> {
        let Some(author_account_id) = operations
            .first()
            .map(|operation| operation.unsigned.id_body.author_account_id)
        else {
            return Ok(Vec::new());
        };
        // Multi-account Seeder: the one commit path of locally signed operations refuses them
        // on a serving-only app, whatever background job signed them.
        if self.app.serving_only() {
            return Err(ScopedRoomError::ServingOnly);
        }
        // Malformed derived jobs are isolated by drain and replaced with scope repair.
        // Storage/authority failures still stop this primary commit.
        epoch_rotation::locked_phase("commit.drain_before", || index::drain(&self.app, room_id))?;
        let mut verified = Vec::with_capacity(operations.len());
        for operation in &operations {
            let body = &operation.unsigned.id_body;
            let authority = authorities.get(&(room_id, body.author_account_id)).ok_or(
                ScopedRoomError::AuthorityUnavailable {
                    room_id,
                    account_id: body.author_account_id,
                },
            )?;
            let record = RoomScopedSupportOperation {
                version: WireVersion::new(),
                scope: body.scope,
                operation_id: operation.unsigned.operation_id,
            };
            verified.push(
                hub_room::verify_scoped_support_signature(&record, operation, authority)?
                    .into_owned_token(),
            );
        }
        let (content, authored_governance): (Vec<_>, Vec<_>) =
            operations.iter().cloned().partition(|operation| {
                operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE
            });
        let revision = self
            .app
            .store()
            .room_scoped_revision(room_id)?
            .saturating_add(1);
        let authored = epoch_rotation::locked_phase("commit.governance_authored", || {
            governance::authored(&self.app, room_id, &authored_governance, revision)
        })?;
        let mut index_batch = index::IndexBatch::new(&self.app, room_id);
        let mut governance_rows = None;
        if let Some(authored) = authored {
            epoch_rotation::locked_phase("commit.plan_governance", || {
                index_batch.plan_governance(
                    &authored.changed_epochs,
                    &authored_governance,
                    &authored.changed_content,
                )
            })?;
            governance_rows = Some(authored.rows);
        }
        for operation in &content {
            match index_batch.judge(operation)? {
                index::ContentJudgment::Store(row) => {
                    if attachment_custody_at_ms.is_some() {
                        index_batch.require_shown(operation, &row)?;
                    }
                    index_batch.store(operation, row)?;
                }
                index::ContentJudgment::Pending(missing) => {
                    return Err(ScopedRoomError::Pending {
                        missing: missing.len(),
                    });
                }
                index::ContentJudgment::Reject(reason) => {
                    return Err(ScopedRoomError::Rejected(reason));
                }
                index::ContentJudgment::HostileCapacity => {
                    return Err(ScopedRoomError::HostileChainCapacity {
                        // N03's retained hostile-chain bound in `index`.
                        limit: 256,
                    });
                }
                // A chain refused above its store floor was cut there.
                index::ContentJudgment::Refused { .. } => {
                    return Err(ScopedRoomError::Rejected(
                        ScopedRejectReason::AfterDenialCutoff,
                    ));
                }
            }
        }
        if let Some(own) = own_poll {
            poll_states::put_definition(index_batch.rows(), own.topic, own.target, &own.stored)?;
        }
        let index::IndexFinish {
            rows: mut index_rows,
            fallout_left,
            own_read_candidates,
        } = epoch_rotation::locked_phase("commit.index_finish", || index_batch.finish())?;
        index_rows.extend(governance_rows.unwrap_or_default());
        let batch = RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(verified)?,
            objects: BoundedVec::new(objects)?,
            index: index_rows,
            deletion_work: false,
            key_bundle_listings: governance::take_bundle_listings(
                &self.app,
                room_id,
                &authored_governance,
            )?,
        };
        // A commit that does not land leaves its governance uncommitted,
        // which the room's lock drops (`governance::RoomLock`).
        let committing = crate::latency_trace::enabled().then(std::time::Instant::now);
        let membership = if authored_governance.is_empty() {
            None
        } else {
            let state = governance::state(&self.app, room_id)?;
            action_capacity::committed_membership(state.as_ref(), author_account_id)
        };
        let mut occupancy =
            membership.map(|_| self.app.action_slots.space_commit(author_account_id));
        let outcome = if let Some(now_ms) = attachment_custody_at_ms {
            self.app
                .store()
                .commit_room_scoped_attachment_origin(
                    &batch,
                    authoring::SCOPED_ROOM_WORK_LIMIT,
                    now_ms,
                )
                .map_err(|error| match error {
                    hub_store::RoomScopedAdmissionError::Physical(error) => {
                        ScopedRoomError::PhysicalBlob(error)
                    }
                    error => ScopedRoomError::Admission(error),
                })?
        } else if let Some((request, receipt)) = completes {
            self.app
                .store()
                .commit_room_scoped_admission_completing_send(
                    &batch,
                    authoring::SCOPED_ROOM_WORK_LIMIT,
                    request,
                    receipt,
                )?
        } else if let Some(OwedRotation { line, due_at_ms }) = owed_rotation {
            self.app
                .store()
                .commit_room_scoped_admission_owing_rotation(
                    &batch,
                    authoring::SCOPED_ROOM_WORK_LIMIT,
                    line,
                    due_at_ms,
                )?
        } else {
            epoch_rotation::locked_phase("commit.store", || {
                self.app
                    .store()
                    .commit_room_scoped_admission(&batch, authoring::SCOPED_ROOM_WORK_LIMIT)
            })?
        };
        governance::note_mirror_commit(&self.app, room_id, &outcome);
        if let (Some(live), Some(occupancy)) = (membership, occupancy.as_mut()) {
            occupancy.committed(room_id, live);
        }
        drop(occupancy);
        let commit_us = crate::latency_trace::micros_since(committing);
        epoch_rotation::locked_phase("commit.governance_committed", || {
            governance::committed(&self.app, room_id, &authored_governance);
        });
        if !authored_governance.is_empty() {
            viewing::mirror_standing_changed(&self.app, room_id);
        }
        // SP-5: the commit above is this write's commit point. Each step
        // below finishes derived state something later finishes too -- the
        // fallout a drain left queued is drained before the room's next
        // commit (SP-2), an own-read marker not reconciled is inferred again
        // on the next read -- so a failure there is a warning: the
        // operations are committed, go out live and are reported as written,
        // and no caller writes them a second time.
        // PERF1: read the fallout queue again only when the commit left any
        // there, so the broadcast below goes out one read sooner.
        #[cfg(test)]
        let post_commit_fails = self
            .app
            .scoped_room_runtime
            .index_knobs()
            .post_commit_fails();
        #[cfg(not(test))]
        let post_commit_fails = false;
        let drained = if post_commit_fails {
            Err(hub_store::StoreError::Corrupt("test: a step after the commit").into())
        } else if fallout_left {
            epoch_rotation::locked_phase("commit.drain_after", || index::drain(&self.app, room_id))
        } else {
            Ok(())
        };
        if let Err(error) = drained {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped commit: draining its fallout failed; the room's next commit drains it"
            );
        }
        purge::continue_moderation_deletion(&self.app, room_id);
        let fresh_own = content
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        match index::reconcile_own_read_for_commit(
            &self.app,
            room_id,
            &own_read_candidates,
            &fresh_own,
        ) {
            Ok(true) if !invalidation_scopes.contains(&StateInvalidationScope::SpaceList) => {
                invalidation_scopes.push(StateInvalidationScope::SpaceList);
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped commit: the own read marker was not reconciled; the next read infers it"
            ),
        }
        tracing::info!(
            target: "hub_latency",
            room = %crate::latency_trace::Short(room_id.as_bytes()),
            ops = operations.len(),
            op = %crate::latency_trace::first_operation(&operations),
            commit_us,
            "live.published"
        );
        // ADR 0055 plan slice S11b1: fan the freshly committed operations
        // out to every connected sync session live, so they need not wait
        // for the next anti-entropy tick. Authored here, each starts a
        // broadcast under gossip
        // (ADR 0055 plan slice M11c).
        let operations = operations
            .into_iter()
            .map(|operation| registry::ScopedLiveOperation {
                operation,
                path: registry::ScopedAdmissionPath::Broadcast,
            })
            .collect();
        self.app.scoped_room_runtime.publish_live(
            room_id,
            registry::ScopedLiveAdmission {
                operations,
                // ADR 0055 plan slice S26: this is always this device's own
                // local authoring, never a peer's session -- see
                // `registry::ScopedLiveAdmission::origin`'s own doc.
                origin: None,
            },
        );
        // ADR 0055 plan slice S18: wake this device's own query layer, the
        // scoped-path counterpart of what every legacy room write already
        // does (see this method's own doc comment above). One event holds
        // at most `MAX_STATE_INVALIDATION_SCOPES`, so a batch touching more
        // -- a revocation's records across many channels (ADR 0055 plan
        // slices S31b and S34a) -- publishes several rather than failing the
        // publish.
        for scopes in invalidation_scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
            let _ = self
                .app
                .publish_state_invalidation(author_account_id, scopes.iter().copied());
        }
        Ok(outcome.stale_key_bundles)
    }
}

/// `epoch_id` of `channel_id` as `state` admits it, when this device can
/// tell how its key is sealed (`key_bundle::epoch_sealing`): `None` for an
/// epoch not the channel's, or one whose bundle Root it cannot verify yet,
/// whose key no cached copy may stand in for.
fn readable_epoch(
    app: &HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
) -> Result<Option<ScopedChannelKeyEpoch>, ScopedRoomError> {
    let Some(epoch) = state.channel_key_epoch_by_id(channel_id, epoch_id).cloned() else {
        return Ok(None);
    };
    match key_bundle::epoch_sealing(app, state, &epoch) {
        Ok(_) => Ok(Some(epoch)),
        Err(ScopedRoomError::Pending { .. }) => Ok(None),
        Err(other) => Err(other),
    }
}

/// How often [`merge_over_changes`] merges at most.
const AUTHORITY_MERGE_ATTEMPTS: usize = 4;

/// Runs `merge`, a merge of an account's governance prepared on a snapshot
/// of it, again while another writer -- a second session relaying the same
/// account -- changed the snapshot before it committed: each run reads
/// afresh.
fn merge_over_changes<T>(
    mut merge: impl FnMut() -> Result<T, hub_store::PeerGovernanceStoreError>,
) -> Result<T, hub_store::PeerGovernanceStoreError> {
    for _ in 1..AUTHORITY_MERGE_ATTEMPTS {
        match merge() {
            Err(hub_store::PeerGovernanceStoreError::FrontierChanged) => {}
            settled => return settled,
        }
    }
    merge()
}

/// The key of `epoch_id` this process opened already, as
/// [`ScopedRoomUseCases::resolve_channel_epoch_key`] hands it out under
/// `state`: the process-local cache's copy, past the same
/// [`readable_epoch`] check. It needs no device, so an admission derives
/// with it what this device's decrypt worker would
/// (`index::IndexBatch::derive_folded`); `None` while nothing opened the key
/// this run, and the content waits for the worker.
fn cached_channel_epoch_key(
    app: &HubApp,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
) -> Result<Option<Arc<ChannelEpochKey>>, ScopedRoomError> {
    if readable_epoch(app, state, channel_id, epoch_id)?.is_none() {
        return Ok(None);
    }
    Ok(app.scoped_room_runtime.cached_channel_epoch_key(epoch_id))
}

/// The message a committed send request names, when it was sent to
/// `channel_id` of `room_id` (FE-02).
fn sent_by_receipt(
    receipt: hub_store::SendReceipt,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<ScopedMessageSent, ScopedRoomError> {
    match receipt {
        hub_store::SendReceipt::Space {
            room_id: sent_room,
            channel_id: sent_channel,
            message_id,
            operation_id,
        } if sent_room == room_id && sent_channel == channel_id => Ok(ScopedMessageSent {
            message_id,
            operation_id,
        }),
        _ => Err(ScopedRoomError::SendRequestMismatch),
    }
}

/// Builds this slice's own [`ChannelMessagePayload`] from a caller's plain
/// `text` (ADR 0055 plan slice S23, decision 21), for the text-only
/// authoring behind [`ScopedRoomUseCases::send_text`],
/// [`ScopedRoomUseCases::send_reply`] and [`ScopedRoomUseCases::edit_text`],
/// so `attachments` is always empty here: a message with attachments is
/// authored by `attachment_authoring`, and an edit fills in the ones its
/// message shows.
///
/// `text.is_empty()` becomes the payload's own `None`: the payload's own
/// doc comment requires `None` as the single canonical encoding of "no
/// text" and rejects a present-but-empty string as a distinct, redundant
/// encoding of the same fact, so this function must not hand it one. Any
/// other `text` is bound-checked against
/// [`hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES`]
/// through [`ChannelMessageText::new`], and against
/// [`hub_core::limits::MESSAGE_TEXT_CHARS`] characters, both surfacing as
/// [`ScopedRoomError::Limit`] before either caller signs anything -- the
/// framed successor to the old bare-UTF8 format's implicit object-ceiling
/// check (see each caller's own doc comment).
///
/// `refs` (#220) are the references the author may make in `text`, already
/// checked by `text_refs::author_text_refs`.
/// A bot message's embeds and components (docs/design/bot-accounts.md, "Embeds and
/// components").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedBotRich {
    pub embeds: Option<hub_core::bot_messages::BotEmbeds>,
    pub components: Option<hub_core::bot_messages::BotComponents>,
}

fn channel_message_payload(
    text: &str,
    refs: &[TextRef],
) -> Result<ChannelMessagePayload, ScopedRoomError> {
    hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
    let text = if text.is_empty() {
        None
    } else {
        Some(ChannelMessageText::new(text.to_owned())?)
    };
    let mut ext = ChannelMessagePayloadExt::default();
    ext.set_text_refs(refs);
    Ok(ChannelMessagePayload {
        ext,
        version: WireVersion::new(),
        text,
        attachments: BoundedVec::new(Vec::new())?,
    })
}

/// The body an edit of a message showing `shown` carries: `edit`'s text and
/// references (#220), which replace the message's together, and everything
/// else the message shows -- its attachments, its reply (test round 1, T20)
/// and the rest of its extension region, the fields of a newer build
/// included -- as a DM edit keeps its files. Without a shown body (not opened
/// on this device yet) the edit carries its own parts alone.
fn edited_body(
    edit: ChannelMessagePayload,
    shown: Option<ChannelMessageBody>,
) -> ChannelMessageBody {
    let Some(shown) = shown else {
        return ChannelMessageBody {
            payload: edit,
            reply_to: None,
        };
    };
    let mut ext = shown.payload.ext;
    ext.channel_refs = edit.ext.channel_refs;
    ext.member_refs = edit.ext.member_refs;
    ext.role_refs = edit.ext.role_refs;
    ChannelMessageBody {
        payload: ChannelMessagePayload {
            attachments: shown.payload.attachments,
            ext,
            ..edit
        },
        reply_to: shown.reply_to,
    }
}

/// `account_id`'s accepted authority for `room_id` from its governance
/// `operations`, reducing to `commitment`, carrying `historical` beside its
/// current manifest -- the manifests its governance history held (ADR 0055
/// plan slice S37d, `hub_viewbase::historical_manifests`), and for a peer
/// every trusted one stored -- so an operation signed under any of them
/// verifies by the historical signer check. Should they not validate
/// together, the authority carries its current manifest alone, as before any
/// history was kept: an operation signed under an older manifest then waits
/// on a newer authority, bounded like any stale one.
fn accepted_authority_with_history(
    room_id: RoomId,
    account_id: AccountId,
    commitment: ManifestAuthorityCommitment,
    operations: Vec<GovernanceEnvelope>,
    historical: Vec<DeviceManifest>,
) -> Result<AcceptedRoomAccountAuthority, ScopedRoomError> {
    if historical.is_empty() {
        return Ok(AcceptedRoomAccountAuthority::new(
            room_id,
            account_id,
            commitment,
            operations,
            Vec::new(),
        )?);
    }
    match AcceptedRoomAccountAuthority::new(
        room_id,
        account_id,
        commitment.clone(),
        operations.clone(),
        historical,
    ) {
        Ok(authority) => Ok(authority),
        Err(error) => {
            tracing::warn!(
                room = ?room_id,
                account = ?account_id,
                ?error,
                "scoped rooms: an account's manifest history did not validate; keeping its \
                 current manifest alone"
            );
            Ok(AcceptedRoomAccountAuthority::new(
                room_id,
                account_id,
                commitment,
                operations,
                Vec::new(),
            )?)
        }
    }
}

/// Refuses content in a voice channel before anything is signed (plan
/// milestone M12, ADR 0055 decision 43), with the reason the content
/// index would reject it with: a voice channel carries no messages, edits,
/// attachments, reactions or tombstones. Content in a deleted channel or
/// Space is refused first (ADR 0055 plan slice S41c,
/// [`channel_settings::require_live_channel`]).
fn require_text_channel(
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<(), ScopedRoomError> {
    channel_settings::require_live_channel(state, channel_id)?;
    if state.channel_type(channel_id) == Some(RoomChannelType::VOICE) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::VoiceChannelContent,
        ));
    }
    Ok(())
}

/// Plan slice S1: whether a channel of `channel_type` carries messages -- a
/// text channel or an app room, whose writer lanes carry them too. A voice
/// channel carries only live voice.
pub(crate) fn carries_messages(channel_type: RoomChannelType) -> bool {
    channel_type == RoomChannelType::TEXT
        || channel_type == RoomChannelType::APP
        || channel_type == RoomChannelType::FORUM
}

/// A `CHANNEL_ACCESS_GRANTED` giving `grantee` `mode` access and `history`
/// as its history entitlement (ADR 0055 plan slices S34c, S34d and S35).
fn access_granted_control(
    grantee: RoomChannelAccessGrantee,
    mode: RoomChannelAccessMode,
    history: RoomHistoryEntitlement,
) -> Result<RoomScopedControlAction, ScopedRoomError> {
    let action = RoomChannelAccessGrantedAction {
        version: WireVersion::new(),
        grantee,
        history,
        mode,
        ext: Default::default(),
    };
    Ok(RoomScopedControlAction::channel_access_granted(&action)?)
}

/// ADR 0055 plan slice S35: every reader of `channel_id` that reads its
/// whole retained history in `granted`, the governance with a new channel
/// access grant, and not in `before`, the one without it, under the membership
/// incarnation it reads under -- whom the grant's batch seals every retained
/// epoch it lacks.
fn gained_history_readers(
    app: &crate::HubApp,
    before: &GovernanceState,
    granted: &GovernanceState,
    channel_id: RoomChannelId,
) -> Result<Vec<(AccountId, RoomOperationId)>, ScopedRoomError> {
    let readers: BTreeSet<AccountId> = epoch_rotation::history_readers(app, before, channel_id)?
        .into_iter()
        .map(|(account_id, _)| account_id)
        .collect();
    Ok(epoch_rotation::history_readers(app, granted, channel_id)?
        .into_iter()
        .filter(|(account_id, _)| !readers.contains(account_id))
        .collect())
}

/// Refuses, before anything is signed, a channel access grantee `state`
/// shows a grant could give nothing (ADR 0055 plan slice S34d): a member
/// grantee whose membership is not its subject's current incarnation
/// ([`ScopedRoomError::NotSpaceMember`] naming the subject), and a role
/// grantee that does not stand ([`ScopedRoomError::RoleNotFound`]), which
/// nobody holds.
fn require_grantee(
    state: &GovernanceState,
    room_id: RoomId,
    grantee: RoomChannelAccessGrantee,
) -> Result<(), ScopedRoomError> {
    match grantee {
        RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id,
        } if state.membership(account_id) != Some(membership_operation_id) => {
            Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id,
            })
        }
        RoomChannelAccessGrantee::Role { role_id } if state.role(role_id).is_none() => {
            Err(ScopedRoomError::RoleNotFound { room_id, role_id })
        }
        _ => Ok(()),
    }
}

/// ADR 0055 plan slice S34f: every account that reads `channel_id` in
/// `granted`, the governance with a new channel access grant, and not in
/// `before`, the one without it -- the accounts the authoring device introduces
/// itself to (`session_runtime::ScopedIntroductions`). None when the grant
/// leaves the channel open: a grant to everyone needs no introduction.
fn gained_private_readers(
    before: &GovernanceState,
    granted: &GovernanceState,
    channel_id: RoomChannelId,
) -> Vec<AccountId> {
    if !granted.is_private(channel_id) {
        return Vec::new();
    }
    let readers = before.channel_readers(channel_id);
    granted
        .channel_readers(channel_id)
        .into_iter()
        .filter(|account_id| !readers.contains(account_id))
        .collect()
}

/// Refuses, before anything is signed and in the reducer's own order, a
/// channel's access governance by `account_id` (ADR 0055 plan slice S34d):
/// without `manage_channels` as [`ScopedRoomError::Rejected`] with
/// `denied`, and without access to the channel -- or for a channel `state`
/// does not know -- as [`ScopedRoomError::NoChannelAccess`].
fn require_channel_manager(
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    denied: ScopedRejectReason,
) -> Result<(), ScopedRoomError> {
    let manages_channels = state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
    if !manages_channels {
        return Err(ScopedRoomError::Rejected(denied));
    }
    if state.channel_access(account_id, channel_id).is_none() {
        return Err(ScopedRoomError::NoChannelAccess {
            room_id,
            channel_id,
            account_id,
        });
    }
    Ok(())
}

/// The scale lab's view of how `room_id`'s operations reach this device
/// (`crate::lab_support::LabAdmissionPaths`): each operation the room newly
/// admits, as it is admitted, with how it came -- `"authored"`, `"pushed"`
/// (an eager push, or a graft's answer), `"released"` from the pending
/// buffer, or `"pulled"` through anti-entropy or a repair.
#[cfg(feature = "scale-lab")]
pub(crate) fn lab_admission_paths(
    app: &HubApp,
    room_id: RoomId,
) -> tokio::sync::mpsc::UnboundedReceiver<(RoomOperationId, &'static str, std::time::Instant)> {
    let mut live = app.scoped_room_runtime.subscribe_live(room_id);
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match live.recv().await {
                Ok(admission) => {
                    for admitted in admission.operations {
                        let path = match admitted.path {
                            registry::ScopedAdmissionPath::Broadcast => "authored",
                            registry::ScopedAdmissionPath::Pushed { .. } => "pushed",
                            registry::ScopedAdmissionPath::Released => "released",
                            registry::ScopedAdmissionPath::Pulled => "pulled",
                        };
                        let id = admitted.operation.unsigned.operation_id;
                        if sender
                            .send((id, path, tokio::time::Instant::now().into_std()))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
    receiver
}

/// The scale lab: why `operation_id` last waited in one of `app`'s pending
/// buffers, as its pending reason reads, and what it was missing, if it
/// ever waited.
#[cfg(feature = "scale-lab")]
pub(crate) fn lab_pending_reason(
    app: &HubApp,
    operation_id: RoomOperationId,
) -> Option<(String, Vec<RoomOperationId>)> {
    app.scoped_room_runtime.lab_pending_reason(operation_id)
}

/// The scale lab: every session event counted so far, as `name=count`
/// pairs (`metrics::SessionEvent`).
#[cfg(feature = "scale-lab")]
pub(crate) fn lab_session_events() -> String {
    metrics::session_events().to_string()
}

/// ADR 0062 round 3, swarm hooks only: while set, this process signs Space governance as a
/// thief's modified client would -- under the newest manifest that still lists the device, and
/// kept even when this device's own evaluator gives it no effect -- so real-network runs can
/// show what every member does with a removed device's backdated record.
#[cfg(any(test, feature = "swarm-hooks"))]
static HISTORICAL_SIGNER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `room_id`'s governance as every read sees it now, for the swarm's probes.
#[cfg(feature = "swarm-hooks")]
pub(crate) fn governance_state_for_hooks(
    app: &HubApp,
    room_id: RoomId,
) -> Result<std::sync::Arc<hub_room::GovernanceState>, String> {
    governance::state(app, room_id).map_err(|error| error.to_string())
}

/// Sets the historical signer ([`HISTORICAL_SIGNER`]).
#[cfg(feature = "swarm-hooks")]
pub fn set_swarm_hooks_historical_signer(on: bool) {
    HISTORICAL_SIGNER.store(on, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(any(test, feature = "swarm-hooks"))]
fn swarm_hooks_historical_signer() -> bool {
    HISTORICAL_SIGNER.load(std::sync::atomic::Ordering::SeqCst)
}
