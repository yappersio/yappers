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

pub(crate) const ROOM_SUPPORT_MARKERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_markers");
pub(crate) const ROOM_SUPPORT_PAGES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_pages");
pub(crate) const ROOM_SUPPORT_OPERATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_operations");
pub(crate) const ROOM_SUPPORT_DOCUMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_documents");
pub(crate) const ROOM_SUPPORT_SELECTORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_selectors");
pub(crate) const ROOM_SUPPORT_TREE_BRANCHES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_tree_branches");
pub(crate) const ROOM_SUPPORT_TREE_LEAVES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_support_tree_leaves");
pub(crate) const ROOM_SCOPED_CHECKPOINT_ACCEPTED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_checkpoint_accepted");
pub(crate) const ROOM_SCOPED_CHECKPOINT_TIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_checkpoint_tips");
pub(crate) const ROOM_SCOPED_DURABLE_OPERATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_durable_operations");
pub(crate) const ROOM_SCOPED_DURABLE_DOCUMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_durable_documents");
pub(crate) const ROOM_SCOPED_DURABLE_DOCUMENT_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_durable_document_index");
pub(crate) const ROOM_SCOPED_ADMISSION_SCOPES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_scopes");
pub(crate) const ROOM_SCOPED_ADMISSION_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_heads");
pub(crate) const ROOM_SCOPED_ADMISSION_OBJECTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_objects");
pub(crate) const ROOM_SCOPED_ADMISSION_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("room_scoped_admission_revision");
pub(crate) const ROOM_SCOPED_READ_MARKERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_read_markers");
// ADR 0055 plan slice M07e1, owner decision 57: the highest author sequence of
// each of the local account's writer-lane chains another account is known to
// hold (schema 67).
pub(crate) const ROOM_SCOPED_DELIVERY_WATERMARKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_delivery_watermarks");
// ADR 0055 plan slice P3: the highest admitted operation of each author chain,
// by room, scope, author account, device and device generation (schema 68).
pub(crate) const ROOM_SCOPED_AUTHOR_CHAIN_TIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_author_chain_tips");
// ADR 0055 plan slice S25b1, owner decision 23: the device-local pending
// join-request book (schema 58).
pub(crate) const ROOM_SCOPED_JOIN_REQUESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_join_requests");
// ADR 0055 plan slice S44c, owner decision 79: each member account's
// last-seen evidence, by room and account (schema 69).
pub(crate) const ROOM_SCOPED_LAST_SEEN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_last_seen");
// ADR 0055 plan slice S37a, owner decision 67: how this device came to hold
// each Space and when it first admitted its genesis, by room (schema 69).
pub(crate) const ROOM_SCOPED_ROOM_ORIGIN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_room_origin");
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
pub(crate) const ROOM_SCOPED_CHAIN_POSITIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::CHAIN_POSITIONS;
pub(crate) const ROOM_SCOPED_CONTENT: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::CONTENT;
pub(crate) const ROOM_SCOPED_CHAINS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::CHAINS;
pub(crate) const ROOM_SCOPED_HELD_CHAINS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::HELD_CHAINS;
pub(crate) const ROOM_SCOPED_LANES: TableDefinition<&[u8], &[u8]> = crate::room_scoped_index::LANES;
pub(crate) const ROOM_SCOPED_TIMELINE: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::TIMELINE;
pub(crate) const ROOM_SCOPED_MESSAGES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MESSAGES;
pub(crate) const ROOM_SCOPED_TOUCHES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::TOUCHES;
pub(crate) const ROOM_SCOPED_CHAIN_TOUCHES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::CHAIN_TOUCHES;
pub(crate) const ROOM_SCOPED_MESSAGE_IDS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MESSAGE_IDS;
pub(crate) const ROOM_SCOPED_EPOCH_CONTENT: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::EPOCH_CONTENT;
pub(crate) const ROOM_SCOPED_KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::KEY_GRANTS;
pub(crate) const ROOM_SCOPED_SEAL_RECIPIENTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::SEAL_RECIPIENTS;
pub(crate) const ROOM_SCOPED_KEY_HISTORY_GRANTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::KEY_HISTORY_GRANTS;
// Kick cost 1b: who holds each seal's keys, one row per seal. Added after the
// v1 baseline: see `ADDED_TABLES`.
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
pub(crate) const ROOM_SCOPED_SCOPE_REVISION: TableDefinition<&[u8], u64> =
    crate::room_scoped_index::SCOPE_REVISION;
pub(crate) const ROOM_SCOPED_FALLOUT: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::FALLOUT;
pub(crate) const ROOM_SCOPED_INDEX_META: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::INDEX_META;
pub(crate) const ROOM_SCOPED_LOSS_SNAPSHOTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::LOSS_SNAPSHOTS;
pub(crate) const ROOM_SCOPED_REFUSALS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REFUSALS;
// P-SPACE-AUTHZ (schema 84): each writer lane chain's anchors.
pub(crate) const ROOM_SCOPED_LANE_ANCHORS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::LANE_ANCHORS;
// ADR 0055 plan slice S46e (schema 72, design section 3.7, M8): this device's
// own late-unread record, by account, room and channel.
pub(crate) const ROOM_SCOPED_LATE_UNREAD: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::LATE_UNREAD;
// ADR 0055 plan slice S46f (schema 72): this device's decrypt worker's
// queue and what it derived -- reaction chips and the attachment references.
pub(crate) const ROOM_SCOPED_DECRYPT_QUEUE: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::DECRYPT_QUEUE;
// #51: signed reaction states and their reactor index. Added after the v1
// baseline: see `ADDED_TABLES`.
pub(crate) const ROOM_SCOPED_REACTION_STATES: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_STATES;
pub(crate) const ROOM_SCOPED_REACTION_REACTORS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_REACTORS;
pub(crate) const ROOM_SCOPED_REACTION_CHIPS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::REACTION_CHIPS;
pub(crate) const ROOM_SCOPED_ATTACHMENT_REFS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::ATTACHMENT_REFS;
pub(crate) const ROOM_SCOPED_MESSAGE_PAYLOAD_REFS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MESSAGE_PAYLOAD_REFS;
// P2.1 (schema 88, ADR 0057 D10): the mentions this device's decrypt worker
// found, and each local account's unread count per channel.
pub(crate) const ROOM_SCOPED_MENTIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::MENTIONS;
pub(crate) const ROOM_SCOPED_UNREAD_COUNTERS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::UNREAD_COUNTERS;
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
pub(crate) const ROOM_SCOPED_GOV_MEMBER_COUNTS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_MEMBER_COUNTS;
pub(crate) const ROOM_SCOPED_GOV_ATTESTATIONS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_ATTESTATIONS;
pub(crate) const ROOM_SCOPED_GOV_STUBS: TableDefinition<&[u8], &[u8]> =
    crate::room_scoped_index::GOV_STUBS;
/// P-FORWARD-COMPAT D9: what this build received but could not apply
/// (`crate::parked_unknown`).
pub(crate) const PARKED_UNKNOWN: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("parked_unknown");
/// P-ACCOUNT-LOG AL3: the account source signatures this device verified
/// (`crate::account_verified_signatures`).
pub(crate) const ACCOUNT_VERIFIED_SIGNATURES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_verified_signatures");
/// P-NO-CAPS D2: the block index (`crate::account_blocks`).
pub(crate) const ACCOUNT_BLOCKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_blocks");
/// The blocks' bounded history, standing and lifted, with their signed times
/// (`crate::account_blocks`'s "Block intervals").
pub(crate) const ACCOUNT_BLOCK_INTERVALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_block_intervals");
/// P-RANGED-HISTORY part 1: the floor each writer-lane chain is held from
/// (`crate::room_scoped_lane_floor`).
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
pub(crate) const PAIRING_BOOTSTRAP_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("pairing_bootstrap_state");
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
// A-9 (schema 87): one row per pending outbox delivery, keyed by sender account, recipient account
// and delivery id and holding its next retry time, so a route's retry sweep reads its own rows.
pub(crate) const OUTBOX_PENDING_ROUTES: TableDefinition<&[u8], u64> =
    TableDefinition::new("outbox_pending_routes");
pub(crate) const PACKET_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_allocators");
pub(crate) const PACKET_NONCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_nonces");
pub(crate) const PACKET_SEQUENCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_sequences");
pub(crate) const PACKET_EVIDENCE_USAGE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("packet_evidence_usage");
pub(crate) const INBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox");
pub(crate) const INBOX_RETENTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_retention");
pub(crate) const INBOX_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_usage");
pub(crate) const INBOX_PROCESSING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_processing");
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
pub(crate) const LOCAL_MAILBOX_ROUTES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_mailbox_routes");
pub(crate) const LOCAL_MAILBOX_ROUTE_GRACE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_mailbox_route_grace");
pub(crate) const MAILBOX_TERMINAL: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_terminal");
pub(crate) const MAILBOX_RECEIPT_OBLIGATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_receipt_obligations");
pub(crate) const MAILBOX_RECEIPT_OBLIGATION_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_receipt_obligation_usage");
pub(crate) const MAILBOX_RECEIPT_OBLIGATION_EXPIRY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_receipt_obligation_expiry");
pub(crate) const MAILBOX_RECEIPT_OBLIGATION_SENDERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_receipt_obligation_senders");
pub(crate) const MAILBOX_RECEIPT_OBLIGATION_DUE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("mailbox_receipt_obligation_due");
pub(crate) const RELATIONSHIP_EVENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_events");
pub(crate) const RELATIONSHIP_LANE_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_lane_index");
pub(crate) const RELATIONSHIP_LANE_REDUCTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_lane_reduction");
pub(crate) const RELATIONSHIP_LANE_QUARANTINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_lane_quarantine");
pub(crate) const RELATIONSHIP_SELECTOR_QUARANTINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_selector_quarantine");
pub(crate) const RELATIONSHIP_QUARANTINE_FRONTIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_quarantine_frontier");
pub(crate) const RELATIONSHIP_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_usage");
pub(crate) const RELATIONSHIP_PEER_RESERVATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_peer_reservations");
pub(crate) const RELATIONSHIP_RETIREMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_retirements");
pub(crate) const RELATIONSHIP_RETIREMENT_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_retirement_usage");
pub(crate) const RELATIONSHIP_INBOUND_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_order");
pub(crate) const RELATIONSHIP_INBOUND_ORDER_PEERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_inbound_order_peers");
pub(crate) const RELATIONSHIP_DIRECTORY_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_directory_usage");
pub(crate) const RELATIONSHIP_PUBLICATION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_publication");
pub(crate) const RELATIONSHIP_EVENT_PUBLICATION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_event_publication");
pub(crate) const RELATIONSHIP_STAGING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("relationship_staging");
pub(crate) const ACCOUNT_VIEW_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_checkpoints");
// P-ACCOUNT-LOG AL1 (schema 81): each account's account-view evidence revision, bumped by every
// write that changes a row the evidence loader reads (see `account_evidence`).
pub(crate) const ACCOUNT_EVIDENCE_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("account_evidence_revision");
// MEDIUM-4: per account, the peers its last published account view shows Accepted, kept while
// only relationship peers' own evidence changes, and the pairs whose evidence changed since
// (see `account_evidence`).
pub(crate) const ACCOUNT_VIEW_ACCEPTED_CONTACTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_accepted_contacts");
pub(crate) const ACCOUNT_VIEW_TOUCHED_PAIRS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_touched_pairs");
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
pub(crate) const PHYSICAL_BLOB_GC_CLAIMS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::GC_CLAIMS;
// BE-02 (schema 124): each record nothing holds by when it may be collected
// (`eligible after || blob`), empty rows derived from the records.
pub(crate) const PHYSICAL_BLOB_ELIGIBLE: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::ELIGIBLE;
pub(crate) const STREAM_SESSIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("stream_sessions");
pub(crate) const STREAM_RESUME_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("stream_resume_state");
pub(crate) const STREAM_RESUME_TICKETS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("stream_resume_tickets");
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
    ROOM_SCOPED_DURABLE_DOCUMENTS,
    ROOM_SCOPED_DURABLE_DOCUMENT_INDEX,
    ROOM_SCOPED_CHECKPOINT_ACCEPTED,
    ROOM_SCOPED_CHECKPOINT_TIPS,
    ROOM_SCOPED_ADMISSION_SCOPES,
    ROOM_SCOPED_ADMISSION_HEADS,
    ROOM_SCOPED_ADMISSION_OBJECTS,
    MANIFEST_STATE,
    MANIFEST_CANDIDATE_STATE,
    DOCUMENT_ACCOUNT_STATE,
    DOCUMENT_ORIGIN_DESCRIPTORS,
    RELATIONSHIP_EVENTS,
    RELATIONSHIP_LANE_INDEX,
    RELATIONSHIP_LANE_REDUCTION,
    RELATIONSHIP_LANE_QUARANTINE,
    RELATIONSHIP_SELECTOR_QUARANTINE,
    RELATIONSHIP_QUARANTINE_FRONTIER,
    RELATIONSHIP_USAGE,
    RELATIONSHIP_PEER_RESERVATIONS,
    RELATIONSHIP_RETIREMENTS,
    RELATIONSHIP_RETIREMENT_USAGE,
    RELATIONSHIP_INBOUND_ORDER,
    RELATIONSHIP_INBOUND_ORDER_PEERS,
    RELATIONSHIP_DIRECTORY_USAGE,
    RELATIONSHIP_PUBLICATION,
    RELATIONSHIP_EVENT_PUBLICATION,
    RELATIONSHIP_STAGING,
    ACCOUNT_VIEW_CHECKPOINTS,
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
// (`room_scoped_outgoing_join`). Added after the v1 baseline: see `ADDED_TABLES`.
pub(crate) const ROOM_SCOPED_OUTGOING_JOINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_outgoing_joins");

pub(crate) const TABLE_NAMES: [&str; 224] = [
    "message_archive_pending_cleanup",
    "physical_blob_owner_locators",
    "mirror_room_progress",
    "mirror_room_interests",
    "mirror_content_interests",
    "message_archive_reactions",
    "own_account_backup_versions",
    "pending_account_restore",
    "room_support_documents",
    "room_support_selectors",
    "room_support_operations",
    "room_support_markers",
    "room_support_pages",
    "room_support_tree_branches",
    "room_support_tree_leaves",
    "room_scoped_checkpoint_accepted",
    "room_scoped_checkpoint_tips",
    "room_scoped_durable_operations",
    "room_scoped_durable_documents",
    "room_scoped_durable_document_index",
    "room_scoped_admission_scopes",
    "room_scoped_admission_heads",
    "room_scoped_admission_objects",
    "room_scoped_admission_revision",
    "room_scoped_read_markers",
    "room_scoped_delivery_watermarks",
    "room_scoped_author_chain_tips",
    "room_scoped_join_requests",
    "room_scoped_last_seen",
    "room_scoped_room_origin",
    "room_scoped_member_profiles",
    "room_scoped_member_names",
    "profile_card_publications",
    "meta",
    "local_source_log",
    "local_source_heads",
    "local_source_usage",
    "local_source_prune_cursors",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "manifests",
    "manifest_state",
    "manifest_candidates",
    "manifest_candidate_state",
    "pairing_bootstraps",
    "pairing_bootstrap_state",
    "pairing_catch_up",
    "outbox",
    "outbox_revisions",
    "outbox_usage",
    "outbox_attempts",
    "outbox_terminal_index",
    "outbox_pending_routes",
    "packet_allocators",
    "packet_nonces",
    "packet_sequences",
    "packet_evidence_usage",
    "inbox",
    "inbox_usage",
    "inbox_retention",
    "inbox_processing",
    "inbox_compaction",
    "replay",
    "replay_bindings",
    "replay_usage",
    "replay_order",
    "receipt_allocators",
    "inbox_receipts",
    "outbox_receipts",
    "documents",
    "document_account_state",
    "document_origin_descriptors",
    "document_recovery",
    "checkpoints",
    "peer_sync_states",
    "local_diagnostics",
    "local_diagnostic_allocators",
    "profile_cache",
    "profile_search_index",
    "local_packet_activity",
    "device_routes",
    "hub_cards",
    "local_mailbox_routes",
    "local_mailbox_route_grace",
    "mailbox_terminal",
    "mailbox_receipt_obligations",
    "mailbox_receipt_obligation_usage",
    "mailbox_receipt_obligation_expiry",
    "mailbox_receipt_obligation_senders",
    "mailbox_receipt_obligation_due",
    "relationship_events",
    "relationship_lane_index",
    "relationship_lane_reduction",
    "relationship_lane_quarantine",
    "relationship_selector_quarantine",
    "relationship_quarantine_frontier",
    "relationship_usage",
    "relationship_peer_reservations",
    "relationship_retirements",
    "relationship_retirement_usage",
    "relationship_inbound_order",
    "relationship_inbound_order_peers",
    "relationship_directory_usage",
    "relationship_publication",
    "relationship_event_publication",
    "relationship_staging",
    "account_view_checkpoints",
    "account_evidence_revision",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_governance_directory_usage",
    "peer_governance_room_recency",
    "hub_card_current",
    "content_pins",
    "content_leases",
    "content_pin_usage",
    "content_lease_contents",
    "content_lease_expiries",
    "content_quarantines",
    "content_resource_policy",
    "physical_blob_records",
    "physical_blob_owners",
    "physical_blob_leases",
    "physical_blob_gc_claims",
    "stream_sessions",
    "stream_resume_state",
    "stream_resume_tickets",
    "audio_sessions",
    "message_archive_records",
    "message_archive_conversations",
    "message_archive_deliveries",
    "message_archive_usage",
    "message_archive_conversation_usage",
    "message_archive_read_cursors",
    "message_archive_timeline",
    "message_archive_log",
    "message_archive_log_meta",
    "message_archive_cursors",
    "message_archive_edits",
    "message_archive_tombstones",
    "message_archive_pending",
    "message_archive_attachments",
    "message_archive_own_floors",
    "message_archive_quarantine",
    "message_archive_read_through_ms",
    "message_archive_clear_through_ms",
    "message_archive_copied_tombstones",
    "message_archive_incoming_tips",
    "message_archive_copied_order",
    "message_archive_copied_counts",
    "room_scoped_chain_positions",
    "room_scoped_content",
    "room_scoped_chains",
    "room_scoped_held_chains",
    "room_scoped_lanes",
    "room_scoped_timeline",
    "room_scoped_messages",
    "room_scoped_touches",
    "room_scoped_chain_touches",
    "room_scoped_message_ids",
    "room_scoped_epoch_content",
    "room_scoped_key_grants",
    "room_scoped_seal_recipients",
    "room_scoped_key_history_grants",
    "room_scoped_key_parts",
    "room_scoped_key_bundles",
    "room_scoped_fingerprints",
    "room_scoped_scope_revision",
    "room_scoped_fallout",
    "room_scoped_index_meta",
    "room_scoped_loss_snapshots",
    "room_scoped_refusals",
    "room_scoped_late_unread",
    "room_scoped_decrypt_queue",
    "room_scoped_reaction_chips",
    "room_scoped_attachment_refs",
    "room_scoped_message_payload_refs",
    "room_scoped_objectless",
    "room_scoped_gov_records",
    "room_scoped_gov_positions",
    "room_scoped_gov_subjects",
    "room_scoped_gov_dependents",
    "room_scoped_gov_frontiers",
    "room_scoped_gov_chains",
    "room_scoped_lane_anchors",
    "room_scoped_mentions",
    "room_scoped_unread_counters",
    "room_scoped_gov_checkpoints",
    "room_scoped_gov_member_counts",
    "room_scoped_gov_attestations",
    "parked_unknown",
    "account_verified_signatures",
    "room_scoped_gov_stubs",
    "account_blocks",
    "room_scoped_lane_floors",
    "room_scoped_history_window",
    "room_scoped_backfill_cursors",
    "account_backup_adoptions",
    "backup_trust_records",
    "backup_held_copies",
    "backup_held_meta",
    "backup_holder_checks",
    "own_room_link_keys",
    "restore_rendezvous_grants_held",
    "restore_rendezvous_grants_sent",
    "account_block_intervals",
    "content_pin_due",
    "content_pin_hashes",
    "physical_blob_eligible",
    "pending_sends",
    "pending_send_requests",
    "pending_send_receipts",
    "dm_sibling_carrier",
    "dm_sibling_carrier_order",
    "account_view_accepted_contacts",
    "account_view_touched_pairs",
    "room_scoped_outgoing_joins",
    "room_scoped_seal_holders",
    "room_scoped_reaction_states",
    "room_scoped_reaction_reactors",
];

/// Tables of [`TABLE_NAMES`] added after the v1 baseline: each holds local
/// bookkeeping only and starts empty, so a store of the baseline that lacks
/// one opens and gains it (`schema_init`), never refused. Every other table
/// stays exact.
pub(crate) const ADDED_TABLES: [&str; 4] = [
    "room_scoped_outgoing_joins",
    "room_scoped_seal_holders",
    "room_scoped_reaction_states",
    "room_scoped_reaction_reactors",
];

/// #51: tables an older store may still hold and this build no longer
/// opens. P6 replaces this.
pub(crate) const RETIRED_TABLES: [&str; 2] =
    ["room_scoped_reaction_cache", "room_scoped_reaction_winners"];

pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";
