use redb::TableDefinition;

// P-ACCOUNT-BACKUP schema 105: counter reservations and signed observation floor,
// independent of the mnemonic confirmation marker. No encrypted payload lives here.
pub(crate) const OWN_ACCOUNT_BACKUP_VERSIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("own_account_backup_versions");
// M2 schema108: local progress/epochs and bidirectional shared content interests.
// No membership, key or read authority is stored in these tables.
pub(crate) const MIRROR_ROOM_PROGRESS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mirror_room_progress");
pub(crate) const MIRROR_ROOM_INTERESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mirror_room_interests");
pub(crate) const MIRROR_CONTENT_INTERESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mirror_content_interests");

pub(crate) const ROOM_SCOPED_DURABLE_OPERATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_durable_operations");
pub(crate) const ROOM_SCOPED_ADMISSION_SCOPES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_scopes");
pub(crate) const ROOM_SCOPED_ADMISSION_OBJECTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_objects");
pub(crate) const ROOM_SCOPED_READ_MARKERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_read_markers");
// ADR 0055 plan slice M07e1, decision 57: the highest author sequence of
// each of the local account's writer-lane chains another account is known to
// hold (schema 67).
pub(crate) const ROOM_SCOPED_DELIVERY_WATERMARKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_delivery_watermarks");
// ADR 0055 plan slice S25b1, decision 23: the device-local pending
// join-request book (schema 58).
pub(crate) const ROOM_SCOPED_JOIN_REQUESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_join_requests");
// The join denials a book holds, by room, requester and link (`room_scoped_join_request`).
pub(crate) const ROOM_SCOPED_JOIN_DENIALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_join_denials");
// US-08: how many new join requests each room's full book refused, by room
// (`room_scoped_join_request`).
pub(crate) const ROOM_SCOPED_JOIN_REFUSALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_join_refusals");
// ADR 0055 plan slice S44c, decision 79: each member account's
// last-seen evidence, by room and account (schema 69).
pub(crate) const ROOM_SCOPED_LAST_SEEN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_last_seen");
// ADR 0055 plan slice S37a, decision 67: how this device came to hold
// each Space and when it first admitted its genesis, by room (schema 69).
pub(crate) const ROOM_SCOPED_ROOM_ORIGIN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_room_origin");
// #170: this device's member-side Space wake registrations, by account and
// room, and the stable push route tag that identifies it (`space_wake`).
pub(crate) const SPACE_WAKE_MEMBERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_members");
pub(crate) const SPACE_WAKE_ROUTES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_routes");
// #170: the waker side's one registration per member device, by room,
// account and device (`space_wake`).
pub(crate) const SPACE_WAKE_REGISTRATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_registrations");
// #170: how many registration rows each room holds, so the waker's room list
// and the per-room cap never scan the registration table.
pub(crate) const SPACE_WAKE_REGISTRATION_COUNTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_registration_counts");
// M6: the cleared revision floor of each member device the waker dropped, by
// room, account and device, so a replayed older registration never revives it.
pub(crate) const SPACE_WAKE_CLEARED_REGISTRATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_cleared_registrations");
// M6: how many cleared floors each room holds, so the per-room bound on them is one read.
pub(crate) const SPACE_WAKE_CLEARED_REGISTRATION_COUNTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_wake_cleared_registration_counts");
// Plan slice S47b (ADR 0039): each member account's newest verified room
// member profile card, by room and account (schema 71).
pub(crate) const ROOM_SCOPED_MEMBER_PROFILES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_member_profiles");
// P-PRESENCE-SCALE section 3: what each stored card names -- profile
// revision, display name and photo -- by room and account, kept beside the
// card so a member list reads no signed card (schema 85).
pub(crate) const ROOM_SCOPED_MEMBER_NAMES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_member_names");
// Plan slice S47a: the profile card last queued for each accepted contact, by
// contact account (schema 71).
pub(crate) const PROFILE_CARD_PUBLICATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("profile_card_publications");
// ADR 0055 plan slices S46c and S46d (schema 70): the unlimited-channel-
// history design's content index tables. Its governance tables are
// deferred to a later slice (orchestrator decision: compaction and
// authored statements move to after the MVP). See `room_scoped_index` for
// each table's key encoding.
pub(crate) const ROOM_SCOPED_LANES: TableDefinition<&[u8], &[u8]> = crate::room_scoped_index::LANES;
pub(crate) const ROOM_SCOPED_TOUCHES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::TOUCHES;
pub(crate) const ROOM_SCOPED_CHAIN_TOUCHES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::CHAIN_TOUCHES;
pub(crate) const ROOM_SCOPED_KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::KEY_GRANTS;
pub(crate) const ROOM_SCOPED_SEAL_RECIPIENTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::SEAL_RECIPIENTS;
pub(crate) const ROOM_SCOPED_KEY_HISTORY_GRANTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::KEY_HISTORY_GRANTS;
// Kick cost 1b: who holds each seal's keys, one row per seal.
pub(crate) const ROOM_SCOPED_SEAL_HOLDERS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::SEAL_HOLDERS;
// P-KEY-BUNDLE (schema 89): this device's own parts of its key lines' bundles, by room, line
// and epoch, and the whole bundles it holds as sealer or custodian (`room_scoped_key_bundle`).
pub(crate) const ROOM_SCOPED_KEY_PARTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_key_parts");
pub(crate) const ROOM_SCOPED_KEY_BUNDLES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_key_bundles");
pub(crate) const ROOM_SCOPED_FINGERPRINTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::FINGERPRINTS;
pub(crate) const ROOM_SCOPED_FALLOUT: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::FALLOUT;
pub(crate) const ROOM_SCOPED_INDEX_META: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::INDEX_META;
pub(crate) const ROOM_SCOPED_REFUSALS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REFUSALS;
// P-SPACE-AUTHZ (schema 84): each writer lane chain's anchors.
pub(crate) const ROOM_SCOPED_LANE_ANCHORS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::LANE_ANCHORS;
// P-RANGED-HISTORY (2026-11-16): every recorded anchor by channel topic and
// creation time, the newest-first history walk's derived index.
pub(crate) const ROOM_SCOPED_ANCHOR_TIMES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::ANCHOR_TIMES;
// ADR 0055 plan slice S46e (schema 72, design section 3.7, M8): this device's
// own late-unread record, by account, room and channel.
pub(crate) const ROOM_SCOPED_LATE_UNREAD: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::LATE_UNREAD;
// ADR 0055 plan slice S46f (schema 72): this device's decrypt worker's
// queue and what it derived -- reaction chips and the attachment references.
pub(crate) const ROOM_SCOPED_DECRYPT_QUEUE: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::DECRYPT_QUEUE;
// #51: signed reaction states and their reactor index.
pub(crate) const ROOM_SCOPED_REACTION_STATES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_STATES;
pub(crate) const ROOM_SCOPED_REACTION_REACTORS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_REACTORS;
pub(crate) const ROOM_SCOPED_REACTION_CHIPS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_CHIPS;
// Polls: signed definitions, latest-state votes, the reverse voter index, one
// tally row per target and the author's end (`room_scoped_index`).
pub(crate) const ROOM_SCOPED_POLL_DEFINITIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::POLL_DEFINITIONS;
pub(crate) const ROOM_SCOPED_POLL_VOTES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::POLL_VOTES;
pub(crate) const ROOM_SCOPED_POLL_VOTERS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::POLL_VOTERS;
pub(crate) const ROOM_SCOPED_POLL_TALLIES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::POLL_TALLIES;
pub(crate) const ROOM_SCOPED_POLL_ENDS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::POLL_ENDS;
pub(crate) const ROOM_SCOPED_ATTACHMENT_REFS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::ATTACHMENT_REFS;
pub(crate) const ROOM_SCOPED_MESSAGE_PAYLOAD_REFS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MESSAGE_PAYLOAD_REFS;
// P2.1 (schema 88, ADR 0057 D10): the mentions this device's decrypt worker
// found.
pub(crate) const ROOM_SCOPED_MENTIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MENTIONS;
// AutoMod (2026-11-27): the text hashes the repeat rule compares.
pub(crate) const ROOM_SCOPED_AUTOMOD_FINGERPRINTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::AUTOMOD_FINGERPRINTS;
// Space flood #1: the objects this device reclaimed, and each author's
// retained object bytes per channel.
pub(crate) const ROOM_SCOPED_OBJECT_RECLAIMS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::OBJECT_RECLAIMS;
pub(crate) const ROOM_SCOPED_OBJECT_REFERENCES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::OBJECT_REFERENCES;
pub(crate) const ROOM_SCOPED_OBJECT_BUDGETS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::OBJECT_BUDGETS;
// Schema 131 (store consolidation): the consolidated index tables. Content and
// messages by operation; the timeline, unread counters and message ids by topic,
// and epoch content by epoch (`room_scoped_index::physical`).
pub(crate) const ROOM_SCOPED_OP_ROWS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::physical::OP_ROWS;
pub(crate) const ROOM_SCOPED_POSTINGS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::physical::POSTINGS;
// Schema 131: each lane's chain positions and states, each scope's admission heads and author
// chain tips (ADR 0055 plan slice P3), and each room's admission revision
// (`room_scoped_index::physical`).
pub(crate) const ROOM_SCOPED_CHAIN_ROWS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::physical::CHAIN_ROWS;
// ADR 0055 plan slice S46g (schema 72): the publications this device stores
// without their channel objects, by room, topic and creation time.
pub(crate) const ROOM_SCOPED_OBJECTLESS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::OBJECTLESS;
// ADR 0055 plan slice S46m (schema 73): the subject model's governance
// tables, written beside every stored governance record.
pub(crate) const ROOM_SCOPED_GOV_RECORDS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_RECORDS;
pub(crate) const ROOM_SCOPED_GOV_POSITIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_POSITIONS;
pub(crate) const ROOM_SCOPED_GOV_SUBJECTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_SUBJECTS;
pub(crate) const ROOM_SCOPED_GOV_DEPENDENTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_DEPENDENTS;
pub(crate) const ROOM_SCOPED_GOV_FRONTIERS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_FRONTIERS;
pub(crate) const ROOM_SCOPED_GOV_CHAINS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_CHAINS;
pub(crate) const ROOM_SCOPED_GOV_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_CHECKPOINTS;
pub(crate) const ROOM_SCOPED_GOV_ATTESTATIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_ATTESTATIONS;
pub(crate) const ROOM_SCOPED_GOV_STUBS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_STUBS;
/// P-FORWARD-COMPAT D9: what this build received but could not apply
/// (`crate::parked_unknown`).
pub(crate) const PARKED_UNKNOWN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("parked_unknown");
/// #182: one friend request this device holds, by local account and peer.
pub(crate) const DM_HISTORY_SHARE_INCOMING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("dm_history_share_incoming");
/// #182: one request this device made of a friend, by local account and peer.
pub(crate) const DM_HISTORY_SHARE_OUTGOING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("dm_history_share_outgoing");
/// #182: when this device first saw each device in a contact's manifest.
pub(crate) const PEER_DEVICE_FIRST_SEEN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_device_first_seen");
/// P-NO-CAPS D2: the block index (`crate::account_blocks`).
pub(crate) const ACCOUNT_BLOCKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_blocks");
/// The blocks' bounded history, standing and lifted, with their signed times
/// (`crate::account_blocks`'s "Block intervals").
pub(crate) const ACCOUNT_BLOCK_INTERVALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_block_intervals");
/// P-RANGED-HISTORY part 1: the floor each writer-lane chain is held from,
/// and the lower segment held below it (`crate::room_scoped_lane_floor`).
pub(crate) const ROOM_SCOPED_LANE_FLOORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_lane_floors");

pub(crate) const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
pub(crate) const PENDING_ACCOUNT_RESTORE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pending_account_restore");
pub(crate) const LOCAL_SOURCE_LOG: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_log");
pub(crate) const LOCAL_SOURCE_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_heads");
pub(crate) const LOCAL_SOURCE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_usage");
// P-ACCOUNT-LOG AL5 (schema 86): per source selector, the account checkpoint its activity pruning
// runs under and the next sequence the pruning reads.
pub(crate) const LOCAL_SOURCE_PRUNE_CURSORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_prune_cursors");
pub(crate) const GOVERNANCE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance");
pub(crate) const GOVERNANCE_FRONTIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_frontier");
pub(crate) const GOVERNANCE_REFERENCED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_referenced");
pub(crate) const MANIFESTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifests");
pub(crate) const MANIFEST_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("manifest_state");
pub(crate) const MANIFEST_CANDIDATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("manifest_candidates");
pub(crate) const MANIFEST_CANDIDATE_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("manifest_candidate_state");
pub(crate) const PAIRING_BOOTSTRAPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pairing_bootstraps");
pub(crate) const PAIRING_CATCH_UP: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pairing_catch_up");
pub(crate) const OUTBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox");
pub(crate) const OUTBOX_REVISIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_revisions");
pub(crate) const OUTBOX_USAGE: TableDefinition<&str, &[u8]> = TableDefinition::new("outbox_usage");
pub(crate) const OUTBOX_ATTEMPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_attempts");
// R-DELIV-1 (schema 78): one empty row per terminal outbox delivery, keyed by
// terminal time and delivery id, so pruning finds the oldest and the count
// (the table's length) without reading the outbox.
pub(crate) const OUTBOX_TERMINAL_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_terminal_index");
// A-9 (schema 87; FIFO since 136): one row per pending outbox delivery, keyed by sender account,
// recipient account, queue sequence and delivery id and holding its next retry time, so a route's
// retry sweep reads its own rows in the order they were queued.
pub(crate) const OUTBOX_PENDING_ROUTES: TableDefinition<&[u8], u64> =
    TableDefinition::new("outbox_pending_routes");
// Hostile audit of land/c2 (B2.4): the latest automatic delivery of each kind (profile card,
// profile-card ask, re-sync answer) from one account to one peer, keyed by sender account,
// peer account and kind and holding its delivery id. A newer one replaces the pending one.
pub(crate) const OUTBOX_AUTOMATIC: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_automatic");
// Re-review of fix/security-fixes (B2.4): the ticket exchange waiting on one friend decision,
// keyed by the decision's delivery id and holding the exchange's send key, so cancelling the
// decision cancels it in one read. Pruned with the decision's terminal row.
pub(crate) const OUTBOX_FOLLOW_UPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_follow_ups");
// The same pending deliveries by sender account and next retry time, so the earliest retry of a
// sender is one row away (code review P1 #9). Derived like the route index.
pub(crate) const OUTBOX_PENDING_DUE: TableDefinition<&[u8], u64> =
    TableDefinition::new("outbox_pending_due");
// When the checks after open last ran in full (`store_health`), by name.
pub(crate) const STORE_AUDIT_STATE: TableDefinition<&str, u64> =
    TableDefinition::new("store_audit_state");
pub(crate) const PACKET_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_allocators");
pub(crate) const INBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox");
pub(crate) const INBOX_RETENTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_retention");
pub(crate) const INBOX_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_usage");
pub(crate) const INBOX_COMPACTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_compaction");
pub(crate) const REPLAY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay");
pub(crate) const REPLAY_BINDINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("replay_bindings");
pub(crate) const REPLAY_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_usage");
// Schema 119 (R01): the replay bindings in store-wide admission order; derived from them.
pub(crate) const REPLAY_ORDER: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_order");
pub(crate) const RECEIPT_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("receipt_allocators");
pub(crate) const INBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_receipts");
pub(crate) const OUTBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_receipts");
pub(crate) const DOCUMENTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("documents");
// Schema 107: deterministic account-core origin metadata only, never authority.
pub(crate) const DOCUMENT_ORIGIN_DESCRIPTORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("document_origin_descriptors");
pub(crate) const DOCUMENT_ACCOUNT_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("document_account_state");
// P-2: the document ids of each account's own documents, so the account half of the account
// view reads no relationship document. Derived from DOCUMENTS and rebuilt once on open when
// absent.
pub(crate) const DOCUMENT_ACCOUNT_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("document_account_index");
pub(crate) const DOCUMENT_RECOVERY: TableDefinition<&[u8], u64> =
    TableDefinition::new("document_recovery");
pub(crate) const CHECKPOINTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("checkpoints");
pub(crate) const PEER_SYNC_STATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_sync_states");
pub(crate) const LOCAL_DIAGNOSTICS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_diagnostics");
pub(crate) const LOCAL_DIAGNOSTIC_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_diagnostic_allocators");
pub(crate) const PROFILE_CACHE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("profile_cache");
pub(crate) const PROFILE_SEARCH_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("profile_search_index");
// P-ACCOUNT-LOG AL2 (schema 81): this device's per-packet activity, newest first by account,
// with a count row per account. See `local_packet_activity` for the key encoding.
pub(crate) const LOCAL_PACKET_ACTIVITY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_packet_activity");
pub(crate) const DEVICE_ROUTES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("device_routes");
pub(crate) const HUB_CARDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("hub_cards");
pub(crate) const LOCAL_HUB_CARDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_hub_cards");
pub(crate) const RELATIONSHIP_EVENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_events");
/// Exact RequestPlain event records, keyed by local account, peer and node ID.
/// They share event quotas but never enter the lane index or lane reductions.
pub(crate) const RELATIONSHIP_REQUEST_NODES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_request_nodes");
/// Each account's events and request nodes in one relationship document, by (local account,
/// peer, author): running counters of the document share (ADR 0065).
pub(crate) const RELATIONSHIP_DIRECTION_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_direction_usage");
pub(crate) const RELATIONSHIP_LANE_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_lane_index");
pub(crate) const RELATIONSHIP_LANE_REDUCTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_lane_reduction");
pub(crate) const RELATIONSHIP_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_usage");
pub(crate) const RELATIONSHIP_PEER_RESERVATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_peer_reservations");
pub(crate) const RELATIONSHIP_INBOUND_ORDER_ALLOCATOR: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_order_allocator");
/// L11: the account's retired relationship incarnations, keyed by local account, peer and
/// incarnation, with no value: a grow-only set, 96 bytes of key per retired incarnation.
pub(crate) const RELATIONSHIP_RETIRED_INCARNATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_retired_incarnations");
pub(crate) const RELATIONSHIP_INBOUND_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_order");
pub(crate) const RELATIONSHIP_INBOUND_ORDER_PEERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_order_peers");
/// The bounded source (mailbox service or direct endpoint) that delivered one peer's
/// current inbound request, keyed by local account and peer.
pub(crate) const RELATIONSHIP_INBOUND_SOURCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_sources");
/// Local-only drops of admitted inbound requests, keyed by local account and peer; the
/// value is the dropped request id. No signed ignore or retirement is written.
pub(crate) const RELATIONSHIP_EVICTED_INBOUND: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_evicted_inbound");
pub(crate) const RELATIONSHIP_DIRECTORY_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_directory_usage");
pub(crate) const RELATIONSHIP_PUBLICATION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_publication");
pub(crate) const RELATIONSHIP_EVENT_PUBLICATION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_event_publication");
pub(crate) const RELATIONSHIP_STAGING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_staging");
pub(crate) const ACCOUNT_VIEW_HEADER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_header");
pub(crate) const ACCOUNT_VIEW_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_state");
pub(crate) const ACCOUNT_VIEW_PEERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_peers");
pub(crate) const ACCOUNT_VIEW_DIRTY_PEERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_dirty_peers");
// Rule G (AP-5): per account, the highest account-core generation this device applied or was
// seeded with, a 4-byte big-endian value, then the 8-byte instant it last rose (L17 catch-up).
// It only rises; a publication never removes it.
pub(crate) const ACCOUNT_CORE_ANCHORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_core_anchors");
// P-ACCOUNT-LOG AL1 (schema 81): each account's account-view evidence revision, bumped by every
// write that changes a row the evidence loader reads (see `account_evidence`).
pub(crate) const ACCOUNT_EVIDENCE_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("account_evidence_revision");
pub(crate) const PEER_GOVERNANCE_EVIDENCE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_evidence");
pub(crate) const PEER_GOVERNANCE_FRONTIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_frontier");
pub(crate) const PEER_GOVERNANCE_REFRESH: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_refresh");
pub(crate) const PEER_GOVERNANCE_STAGING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_staging");
pub(crate) const PEER_GOVERNANCE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_usage");
pub(crate) const PEER_GOVERNANCE_DIRECTORY_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_governance_directory_usage");
// R-SYNC-6 (schema 79): when each peer pair was last used, by a per-local-account logical
// clock (`local account` -> last tick, `local account || peer` -> its tick), so a full room
// budget evicts the least recently used closure first.
pub(crate) const PEER_GOVERNANCE_ROOM_RECENCY: TableDefinition<&[u8], u64> =
    TableDefinition::new("peer_governance_room_recency");
pub(crate) const HUB_CARD_CURRENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("hub_card_current");
pub(crate) const CONTENT_PINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("content_pins");
pub(crate) const CONTENT_LEASES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_leases");
// A-6 (schema 87): what the pin rows take together, so a pin write checks its quota without
// reading the other rows; and the leases by content (`content id || token`) and by expiry
// (`expires at || token`), empty rows, so a lease operation reads only the rows it concerns.
pub(crate) const CONTENT_PIN_USAGE: TableDefinition<&str, u64> =
    TableDefinition::new("content_pin_usage");
pub(crate) const CONTENT_LEASE_CONTENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_lease_contents");
pub(crate) const CONTENT_LEASE_EXPIRIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_lease_expiries");
pub(crate) const CONTENT_QUARANTINES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_quarantines");
// BE-02 (schema 124): each pin by when an eligibility refresh first has work with it
// (`due at || content id`) and by its ciphertext hash (`hash || content id`), empty rows derived
// from the pin rows, so a collection reads the pins it concerns, not every pin.
pub(crate) const CONTENT_PIN_DUE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_pin_due");
pub(crate) const CONTENT_PIN_HASHES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_pin_hashes");
pub(crate) const CONTENT_RESOURCE_POLICY: TableDefinition<&str, &[u8]> =
    TableDefinition::new("content_resource_policy");
/// Device-local "stop resharing" rows: per exact content id or chat, empty
/// values. They grant nothing and never affect the user's own devices.
pub(crate) const STORAGE_UNSHARE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("storage_unshare");
pub(crate) const PHYSICAL_BLOB_RECORDS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::RECORDS;
pub(crate) const PHYSICAL_BLOB_OWNERS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::OWNERS;
// Schema 118: each owner row by owner locator then blob, with one progress row; derived from
// the owner rows, never custody.
pub(crate) const PHYSICAL_BLOB_OWNER_LOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("physical_blob_owner_locators");
pub(crate) const PHYSICAL_BLOB_LEASES: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::LEASES;
// Each physical blob lease by blob and by expiry, empty rows derived from the leases. Every
// open drops all leases, and an operation that finds the row counts apart rebuilds both, so a
// build that does not keep them leaves nothing wrong behind.
pub(crate) const PHYSICAL_BLOB_LEASE_BLOBS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::LEASE_BLOBS;
pub(crate) const PHYSICAL_BLOB_LEASE_EXPIRIES: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::LEASE_EXPIRIES;
pub(crate) const PHYSICAL_BLOB_GC_CLAIMS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::GC_CLAIMS;
// BE-02 (schema 124): each record nothing holds by when it may be collected
// (`eligible after || blob`), empty rows derived from the records.
pub(crate) const PHYSICAL_BLOB_ELIGIBLE: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::ELIGIBLE;
pub(crate) const AUDIO_SESSIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("audio_sessions");
pub(crate) const MESSAGE_ARCHIVE_RECORDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_records");
pub(crate) const MESSAGE_ARCHIVE_CONVERSATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_conversations");
pub(crate) const MESSAGE_ARCHIVE_DELIVERIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_deliveries");
pub(crate) const MESSAGE_ARCHIVE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_usage");
pub(crate) const MESSAGE_ARCHIVE_CONVERSATION_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_conversation_usage");
pub(crate) const MESSAGE_ARCHIVE_READ_CURSORS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_read_cursors");
// P-MULTI-DEVICE-DM (schema 76): the archive's conversation timeline by
// creation time, its DM history log and the log's id and allocator, this
// device's cursor into each sibling's log, and the edit overlays, delete
// tombstones and out-of-order edits and deletes. See
// `message_archive::keys` for each table's key encoding.
pub(crate) const MESSAGE_ARCHIVE_TIMELINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_timeline");
pub(crate) const MESSAGE_ARCHIVE_LOG: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_log");
pub(crate) const MESSAGE_ARCHIVE_LOG_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_log_meta");
pub(crate) const MESSAGE_ARCHIVE_CURSORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_cursors");
pub(crate) const MESSAGE_ARCHIVE_REACTIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_reactions");
// Polls: one sealed definition per marked DM, one latest-state vote per
// (account, peer, target, voter), one tally row per target and the author's
// end.
pub(crate) const MESSAGE_ARCHIVE_POLLS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_polls");
pub(crate) const MESSAGE_ARCHIVE_POLL_VOTES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_poll_votes");
pub(crate) const MESSAGE_ARCHIVE_POLL_TALLIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_poll_tallies");
pub(crate) const MESSAGE_ARCHIVE_POLL_ENDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_poll_ends");
// Polls: the definition this device's own poll message still owes, sealed to
// the device, written in the same commit as the message and removed once a
// definition of that message is held.
pub(crate) const MESSAGE_ARCHIVE_POLL_OWED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_poll_owed");
// #142: one pin register row per (account, peer, target), and the pinned
// targets by change time for the newest-first page.
pub(crate) const MESSAGE_ARCHIVE_DM_PINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pins");
pub(crate) const MESSAGE_ARCHIVE_DM_PINNED_BY_TIME: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pinned_by_time");
// R9 (never-brick): a pin record for a message this device does not hold yet, one per
// (account, peer, target), and the same records by (account, peer, author, record time) for
// each author's bounded window.
pub(crate) const MESSAGE_ARCHIVE_DM_PIN_PENDING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pin_pending");
pub(crate) const MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pin_pending_order");
// R9: every live pin by (account, peer, author, record time), for each author's share.
pub(crate) const MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pin_live_by_author");
// R9: each author's live pin count per conversation, (account, peer, author) -> u64.
pub(crate) const MESSAGE_ARCHIVE_DM_PIN_AUTHOR_LIVE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pin_author_live");
// R9: per (account, peer, target), the order of the newest waiting record the pending window
// dropped; a record at or below it is superseded on every device.
pub(crate) const MESSAGE_ARCHIVE_DM_PIN_DROPPED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_dm_pin_dropped");
pub(crate) const MESSAGE_ARCHIVE_EDITS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_edits");
pub(crate) const MESSAGE_ARCHIVE_TOMBSTONES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_tombstones");
pub(crate) const MESSAGE_ARCHIVE_PENDING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_pending");
// R-STORE-1 and R-FRIEND-3 (schema 77): the archive keeps all history. Who may fetch each DM
// file (by blob hash, with a reverse key space per DM and the backfill state of DMs archived
// before schema 77), each conversation's newest own message, and the record rows a repair
// could not read, kept aside.
pub(crate) const MESSAGE_ARCHIVE_ATTACHMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_attachments");
pub(crate) const MESSAGE_ARCHIVE_OWN_FLOORS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_own_floors");
pub(crate) const MESSAGE_ARCHIVE_QUARANTINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_quarantine");
// Schema 97: monotonic conversation watermarks and author-neutral trusted sibling tombstones.
pub(crate) const MESSAGE_ARCHIVE_READ_THROUGH_MS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_read_through_ms");
pub(crate) const MESSAGE_ARCHIVE_LOCAL_CLEARS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_local_clears");
pub(crate) const MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_local_clear_jobs");
pub(crate) const MESSAGE_ARCHIVE_LOCAL_CLEARED_DELIVERIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_local_cleared_deliveries");
pub(crate) const MESSAGE_ARCHIVE_CLEAR_THROUGH_MS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_clear_through_ms");
pub(crate) const MESSAGE_ARCHIVE_COPIED_TOMBSTONES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_copied_tombstones");
// Schema 98 (MD5, ADR 0056 rule 1): each conversation's incoming tip, a derived cache the read
// watermark reads instead of prefix-scanning the records. Clears rebuild/remove it; incoming
// deletion invalidates grounding. Legacy caches rebuild lazily from a current snapshot.
pub(crate) const MESSAGE_ARCHIVE_INCOMING_TIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_incoming_tips");
// Schema 99: bounded copied-deletion cache indexes; zero counts remove their conversation row.
// The order table also holds the resumable backfill cursor for pre-99 tombstones.
pub(crate) const MESSAGE_ARCHIVE_COPIED_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_copied_order");
pub(crate) const MESSAGE_ARCHIVE_COPIED_COUNTS: TableDefinition<&[u8], u64> =
    TableDefinition::new("message_archive_copied_counts");

//114: derived pending cleanup jobs and bounded discovery cursor; never authority.
pub(crate) const MESSAGE_ARCHIVE_PENDING_CLEANUP: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("message_archive_pending_cleanup");

pub(crate) const REPOSITORY_TABLES: [TableDefinition<&[u8], &[u8]>; 37] = [
    MESSAGE_ARCHIVE_PENDING_CLEANUP,
    ROOM_SCOPED_DURABLE_OPERATIONS,
    ROOM_SCOPED_ADMISSION_SCOPES,
    ROOM_SCOPED_ADMISSION_OBJECTS,
    MANIFEST_STATE,
    MANIFEST_CANDIDATE_STATE,
    DOCUMENT_ACCOUNT_STATE,
    DOCUMENT_ORIGIN_DESCRIPTORS,
    RELATIONSHIP_EVENTS,
    RELATIONSHIP_REQUEST_NODES,
    RELATIONSHIP_DIRECTION_USAGE,
    RELATIONSHIP_LANE_INDEX,
    RELATIONSHIP_LANE_REDUCTION,
    RELATIONSHIP_USAGE,
    RELATIONSHIP_PEER_RESERVATIONS,
    RELATIONSHIP_INBOUND_ORDER_ALLOCATOR,
    RELATIONSHIP_RETIRED_INCARNATIONS,
    RELATIONSHIP_INBOUND_ORDER,
    RELATIONSHIP_INBOUND_ORDER_PEERS,
    RELATIONSHIP_INBOUND_SOURCES,
    RELATIONSHIP_EVICTED_INBOUND,
    RELATIONSHIP_DIRECTORY_USAGE,
    RELATIONSHIP_PUBLICATION,
    RELATIONSHIP_EVENT_PUBLICATION,
    RELATIONSHIP_STAGING,
    ACCOUNT_VIEW_HEADER,
    ACCOUNT_VIEW_STATE,
    ACCOUNT_VIEW_PEERS,
    ACCOUNT_VIEW_DIRTY_PEERS,
    ACCOUNT_CORE_ANCHORS,
    PEER_GOVERNANCE_EVIDENCE,
    PEER_GOVERNANCE_FRONTIER,
    PEER_GOVERNANCE_REFRESH,
    PEER_GOVERNANCE_STAGING,
    PEER_GOVERNANCE_USAGE,
    PEER_GOVERNANCE_DIRECTORY_USAGE,
    HUB_CARD_CURRENT,
];

pub(crate) const ROOM_SCOPED_HISTORY_WINDOW: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_history_window");
pub(crate) const ROOM_SCOPED_BACKFILL_CURSORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_backfill_cursors");
// Schema 119 (P-ACCOUNT-BACKUP): the pending backup-file adoption journal, each side's latest
// root-signed backup trust statement, the encrypted copies held for mutually trusted friends
// with their metadata, and the possession checks of this account's own holders.
pub(crate) const ACCOUNT_BACKUP_ADOPTIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_backup_adoptions");
pub(crate) const BACKUP_TRUST_RECORDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("backup_trust_records");
pub(crate) const BACKUP_HELD_COPIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("backup_held_copies");
pub(crate) const BACKUP_HELD_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("backup_held_meta");
pub(crate) const BACKUP_HOLDER_CHECKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("backup_holder_checks");
// Schema 121 (6e E1): this device's own join link keys, each sealed to the device itself.
pub(crate) const OWN_ROOM_LINK_KEYS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("own_room_link_keys");
// Schema 122 (P-ACCOUNT-BACKUP restore locators): friends' restore rendezvous grants this
// account holds, and the contacts this device queued its own grant for.
pub(crate) const RESTORE_RENDEZVOUS_GRANTS_HELD: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("restore_rendezvous_grants_held");
pub(crate) const RESTORE_RENDEZVOUS_GRANTS_SENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("restore_rendezvous_grants_sent");
// Schema 125 (FE-02): this device's unsent messages, each sealed to the device itself, the
// request index naming each unsent row or committed receipt, and the newest receipts.
pub(crate) const PENDING_SENDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pending_sends");
pub(crate) const PENDING_SEND_REQUESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pending_send_requests");
pub(crate) const PENDING_SEND_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pending_send_receipts");
// Schema 126 (P-SIBLING-MAILBOX-CARRIER): the DM changes this device authored that still owe its
// siblings a mailbox copy, by history log subject (with the carrier key and revision counter),
// and the same intents by history log sequence.
pub(crate) const DM_SIBLING_CARRIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("dm_sibling_carrier");
pub(crate) const DM_SIBLING_CARRIER_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("dm_sibling_carrier_order");

// #35: the join requests this device sent and waits on, by room
// (`room_scoped_outgoing_join`).
pub(crate) const ROOM_SCOPED_OUTGOING_JOINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_outgoing_joins");

// M17: the joins this device accepted as issuer whose key seals it still owes, room || joiner
// account -> empty (`room_scoped_owed_join_seals`).
pub(crate) const ROOM_SCOPED_OWED_JOIN_SEALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_owed_join_seals");

// SEC-1: the channel-key rotations this device still owes, room || line -> due at (Unix ms)
// and a write generation (`room_scoped_owed_rotation`). Device-local and never synced.
pub(crate) const ROOM_SCOPED_OWED_ROTATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_owed_rotation");

// #185: the Spaces this device waits to leave until it holds enough of them
// to sign the leave, by room (`room_scoped_pending_leave`).
pub(crate) const ROOM_SCOPED_PENDING_LEAVES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_pending_leaves");
// T4: the rooms whose purge or prune still has deletion work, so the maintenance pass visits
// only those (`room_scoped_deletion_rooms`).
pub(crate) const ROOM_SCOPED_DELETION_ROOMS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_deletion_rooms");
// 2026-12-02 covers: this device's own uploads of replaced Space images waiting for their
// replacement to settle, one row per Space image slot (`space_image_releases`).
pub(crate) const SPACE_IMAGE_RELEASES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_image_releases");

/// Note 33 S2: one sealed storage row per mini app instance, account || instance -> version ||
/// sealed bytes (`webxdc_storage`). Device-local and never synced.
pub(crate) const WEBXDC_STORAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_storage");

/// Note 33 S3: the mini app instances this device holds, account || instance -> the instance
/// record (`webxdc_instances`). Local metadata; the DM that names the instance is the sync
/// carrier.
pub(crate) const WEBXDC_INSTANCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_instances");
/// Note 33 S3: account || message delivery -> instance, so deleting the instance message finds
/// the rows it owns (`webxdc_instance_messages`).
pub(crate) const WEBXDC_INSTANCE_MESSAGES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_instance_messages");
/// Note 33 S3: one instance's updates in local arrival order, account || instance || local serial
/// -> the update row (`webxdc_updates`).
pub(crate) const WEBXDC_UPDATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_updates");
/// YI-2: each author device's share of an instance, account || instance || author account ||
/// author device -> charged bytes, highest held author serial, edge serial (0 for none). Kept
/// beside the rows so an in-order admission is one point read, not a scan.
pub(crate) const WEBXDC_UPDATE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_update_usage");
/// YI-2 moderation: one Space member purge of one author in one instance, account || instance
/// || author account || purge operation id -> the purge window's first and last signed
/// millisecond (big-endian u64s). A purge's row never changes; its void removes it. Beside them,
/// account || instance -> the fingerprint of the Space purges the rows were last brought to,
/// dropped with every marker change.
pub(crate) const WEBXDC_AUTHOR_PURGES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_author_purges");
/// Note 33 S3: dedupe by an update's author and its per-device sequence, account || instance ||
/// author account || author device || author serial -> local serial, the update's charge
/// against its author's share (`webxdc_update_authors`).
pub(crate) const WEBXDC_UPDATE_AUTHORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_update_authors");
/// Note 33 S3: the newest serial this device holds from each author device of an instance,
/// account || instance || author account || author device -> serial (`webxdc_update_cursors`).
pub(crate) const WEBXDC_UPDATE_CURSORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_update_cursors");
/// Review 5.2: each DM author device's pace, account || instance || author account || author
/// device -> next sequence due || the signed times of its newest effective updates.
pub(crate) const WEBXDC_DM_PACE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_dm_pace");
// Cost item (hunt 2026-11-21): account || instance -> the newest causal entry of each of the
// most recent author devices, one point read per authored update instead of a scan.
pub(crate) const WEBXDC_RECENT_AUTHORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_recent_authors");
// Updates that arrived before the DM that carries their instance.
pub(crate) const WEBXDC_PENDING_UPDATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_pending_updates");
/// Review M2: an instance its owner removed from the chat, account || instance -> the
/// instance message's delivery id, so a re-delivered instance message never recreates it.
/// It goes with the instance message (`webxdc_removed_instances`).
pub(crate) const WEBXDC_REMOVED_INSTANCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_removed_instances");
/// Webxdc S6r2: the app rooms this device opened, room || channel -> empty. Sync pulls an app
/// room's writer lanes only once it is here; it goes when the room is deleted or the Space left.
pub(crate) const WEBXDC_OPENED_APP_ROOMS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_opened_app_rooms");
/// ADR 0069: the instances this exact device sent, account || instance -> empty. Only the
/// sending device hosts a hosted Yapp; a sibling device of the same account never holds the
/// mark, so it opens the Yapp as a member. It goes with the instance.
pub(crate) const WEBXDC_HOSTED_INSTANCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_hosted_instances");
/// "My Yapps": the instances of an account by recency, account || (u64::MAX - last activity ms,
/// big endian) || instance -> empty. One range read gives the newest instances first, so a page
/// never scans the account's instances. Kept with the instance rows (`webxdc_state.rs`).
pub(crate) const WEBXDC_ACTIVITY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_activity");
/// The reverse of [`WEBXDC_ACTIVITY`]: account || instance -> last activity ms (big endian), so a
/// new update finds the index row to move without a scan.
pub(crate) const WEBXDC_ACTIVITY_AT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_activity_at");
/// When this device last opened each instance, account || instance -> ms (big endian). The
/// Yapp data cleanup reads it to find the instances not opened for
/// [`crate::WEBXDC_STALE_AFTER_MS`]; it goes with the instance (`webxdc_state.rs`).
pub(crate) const WEBXDC_OPENED_AT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_opened_at");
/// account -> how many times its instances changed by one added or deleted, so a map of them built
/// in this process knows when it is out of date (`webxdc_state.rs`).
pub(crate) const WEBXDC_INSTANCES_REVISION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_instances_revision");
/// The friend packets authored DM updates still owe (`webxdc_state/outgoing.rs`): account ||
/// peer || instance || author sequence; the key of the account alone marks that the updates
/// stored before packets were owed have been looked through.
pub(crate) const WEBXDC_OWED_PACKETS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_owed_packets");
/// What a Yapp's page was told is accepted and is not authored yet: account || instance ||
/// sequence (`webxdc_state/outgoing.rs`).
pub(crate) const WEBXDC_ACCEPTED_UPDATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_accepted_updates");
/// Setup values of a Yapp being published, until its instance is known: account || setup id
/// (`webxdc_state/outgoing.rs`).
pub(crate) const WEBXDC_OWED_SETUPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_owed_setups");
/// Webview storage rows this build could not read, set aside when their Yapp was opened:
/// account || instance hex || time ms (`webxdc_storage.rs`).
pub(crate) const WEBXDC_STORAGE_ASIDE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("webxdc_storage_aside");

pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";
/// The meta key of the forward marker, `schema_init::MIN_READER_SCHEMA_VERSION`.
pub(crate) const MIN_READER_KEY: &str = "min_reader_level";

pub(crate) const ACCOUNT_BACKUP_FRIENDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_backup_friends");

/// #181: friends' last known display names from a restored backup
/// (`contact_last_known_names`), owner || peer -> UTF-8 name.
pub(crate) const CONTACT_LAST_KNOWN_NAMES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("contact_last_known_names");

/// R-H1: a friend's relationship a backup adoption could not merge
/// (`parked_backup_relationships`), owner || peer -> a format byte and the copy's records.
pub(crate) const PARKED_BACKUP_RELATIONSHIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("parked_backup_relationships");

/// BKP-03: ignores a restored backup carried (`restored_ignores`), owner || peer -> the
/// ignore's signed time, big-endian u64.
pub(crate) const RESTORED_IGNORES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("restored_ignores");

/// #32/#179: the restore backup search window (`restore_backup_search`), one row.
pub(crate) const RESTORE_BACKUP_SEARCH: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("restore_backup_search");

pub(crate) const DM_FILE_REFERENCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("dm_file_references");

pub(crate) const CONTENT_PIN_RECONCILIATION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_pin_reconciliation");

// Friend safety words: which friends this device compared and marked verified, by local account
// then friend account, holding when it was marked. The mark is local only: never synced, backed
// up or exported. See `crate::friend_safety`.
pub(crate) const FRIEND_SAFETY_VERIFICATIONS: TableDefinition<&[u8], u64> =
    TableDefinition::new("friend_safety_verifications");

// #173: the device-local chat lock (`crate::chat_locks`). A row is the account, the target's
// kind (1 DM, 2 room) and its id, holding when it was locked; the settings row is the account's
// hidden-entry flag and salted secret-code hash. Never synced, backed up or exported.
pub(crate) const CHAT_LOCKS: TableDefinition<&[u8], u64> = TableDefinition::new("chat_locks");
pub(crate) const CHAT_LOCK_SETTINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("chat_lock_settings");
/// The durable secret-code attempt throttle: account -> wrong count, last miss and blocked-until
/// times. Device-local; it goes with the rest of the data directory.
pub(crate) const CHAT_LOCK_ATTEMPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("chat_lock_attempts");
// Threads (`crate::thread_local_state`): account, room and thread to this device's read position,
// follow choice and personal hide. Never synced, backed up or exported.
pub(crate) const THREAD_LOCAL_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("thread_local_state");
