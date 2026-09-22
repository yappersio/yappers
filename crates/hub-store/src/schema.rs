use redb::TableDefinition;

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
pub(crate) const ROOM_SCOPED_ADMISSION_KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_key_grants");
pub(crate) const ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE: TableDefinition<&[u8], u64> =
    TableDefinition::new("room_scoped_admission_grant_sequence");
pub(crate) const ROOM_SCOPED_ADMISSION_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("room_scoped_admission_revision");
pub(crate) const ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_epoch_key_grants");
pub(crate) const ROOM_SCOPED_ADMISSION_EPOCH_KEYS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_epoch_keys");
pub(crate) const ROOM_SCOPED_ADMISSION_EPOCH_ANNOUNCEMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_admission_epoch_announcements");
pub(crate) const ROOM_SCOPED_READ_MARKERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_read_markers");
// ADR 0055 plan slice S25b1, owner decision 23: the device-local pending
// join-request book (schema 58).
pub(crate) const ROOM_SCOPED_JOIN_REQUESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_join_requests");

pub(crate) const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
pub(crate) const LOCAL_SOURCE_LOG: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_log");
pub(crate) const LOCAL_SOURCE_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_heads");
pub(crate) const LOCAL_SOURCE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_usage");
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
pub(crate) const PACKET_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_allocators");
pub(crate) const PACKET_NONCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_nonces");
pub(crate) const PACKET_SEQUENCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_sequences");
pub(crate) const PACKET_EVIDENCE_USAGE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("packet_evidence_usage");
pub(crate) const INBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox");
pub(crate) const INBOX_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_usage");
pub(crate) const INBOX_PROCESSING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_processing");
pub(crate) const INBOX_COMPACTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_compaction");
pub(crate) const REPLAY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay");
pub(crate) const REPLAY_BINDINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("replay_bindings");
pub(crate) const REPLAY_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_usage");
pub(crate) const RECEIPT_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("receipt_allocators");
pub(crate) const INBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_receipts");
pub(crate) const OUTBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_receipts");
pub(crate) const DOCUMENTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("documents");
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
pub(crate) const ACTIVITY_PUBLICATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("activity_publications");
pub(crate) const ACTIVITY_RETENTION_READY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("activity_retention_ready");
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
pub(crate) const ACCOUNT_VIEW_VALIDATED_EVIDENCE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_validated_evidence");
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
pub(crate) const HUB_CARD_CURRENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("hub_card_current");
pub(crate) const ROOM_CORE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_core");
pub(crate) const ROOM_CORE_GENERATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_core_generations");
pub(crate) const ROOM_SIBLING_BOOTSTRAP_COMPLETIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_sibling_bootstrap_completions");
pub(crate) const ROOM_JOINED_BOOTSTRAP_PROVIDER_COMPLETIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_joined_bootstrap_provider_completions");
pub(crate) const ROOM_BRANDING: TableDefinition<&[u8], &[u8]> = crate::room_branding::TABLE;
pub(crate) const ROOM_MEMBER_PROFILE_CARDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_member_profile_cards");
pub(crate) const ROOM_FREEZE_OPENINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_freeze_openings");
pub(crate) const ROOM_GENESIS_FREEZE_OPENINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_genesis_freeze_openings");
pub(crate) const ROOM_CHANNEL_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_channel_index");
pub(crate) const ROOM_RETENTION: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_retention");
pub(crate) const ROOM_RETENTION_PENDING: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_retention_pending");
pub(crate) const ROOM_RETENTION_QUARANTINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_retention_quarantine");
pub(crate) const ROOM_SEGMENT: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_segment");
pub(crate) const ROOM_PEER_SYNC_STATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_peer_sync_states");
pub(crate) const ROOM_PROVIDER_BOOKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_provider_books");
pub(crate) const ROOM_BRANDING_PROVIDER_BOOKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_branding_provider_books");
pub(crate) const ROOM_NETWORK_HEALTH: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_network_health");
pub(crate) const ROOM_DURABILITY_BOOKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_durability_books");
pub(crate) const ROOM_OUTBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_outbox");
pub(crate) const ROOM_JOIN_REQUESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_requests");
pub(crate) const ROOM_JOIN_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_grants");
pub(crate) const ROOM_JOIN_GRANT_COMMITMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_grant_commitments");
pub(crate) const ROOM_JOIN_GRANT_INTENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_grant_intents");
pub(crate) const ROOM_OPEN_JOIN_RESULTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_open_join_results");
pub(crate) const ROOM_OPEN_JOIN_ATTEMPT_ROWS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_open_join_attempt_rows");
pub(crate) const ROOM_OPEN_JOIN_ATTEMPT_TUPLES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_open_join_attempt_tuples");
pub(crate) const ROOM_OPEN_JOIN_ATTEMPT_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_open_join_attempt_usage");
pub(crate) const ROOM_APPROVAL_JOIN_ATTEMPT_ROWS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_approval_join_attempt_rows");
pub(crate) const ROOM_APPROVAL_JOIN_ATTEMPT_TUPLES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_approval_join_attempt_tuples");
pub(crate) const ROOM_APPROVAL_JOIN_ATTEMPT_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_approval_join_attempt_usage");
pub(crate) const ROOM_JOIN_INTAKE_ROWS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_rows");
pub(crate) const ROOM_JOIN_INTAKE_TUPLES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_tuples");
pub(crate) const ROOM_JOIN_INTAKE_ROOM_PAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_room_page");
pub(crate) const ROOM_JOIN_INTAKE_PENDING_ROOM_PAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_pending_room_page");
pub(crate) const ROOM_JOIN_INTAKE_PENDING_ROOM_COUNT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_pending_room_count");
pub(crate) const ROOM_JOIN_INTAKE_PENDING_ROOM_EPOCH: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_pending_room_epoch");
pub(crate) const ROOM_JOIN_INTAKE_PENDING_LINK_COUNT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_pending_link_count");
pub(crate) const ROOM_JOIN_INTAKE_EXPIRY: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_expiry");
pub(crate) const ROOM_JOIN_INTAKE_AUTHORITIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_authorities");
pub(crate) const ROOM_JOIN_INTAKE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_join_intake_usage");
pub(crate) const ROOM_APPROVAL_BOOTSTRAP_INTENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_approval_bootstrap_intents");
pub(crate) const ROOM_TERMINAL_GOVERNANCE_NOTICES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_terminal_governance_notices");
pub(crate) const ROOM_TERMINAL_GOVERNANCE_OBLIGATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_terminal_governance_obligations");
pub(crate) const ROOM_TERMINAL_GOVERNANCE_FROZEN_CORE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_terminal_governance_frozen_core");
pub(crate) const ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_OUTBOX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_terminal_governance_acceptance_outbox");
pub(crate) const ROOM_INVITE_DELIVERIES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_invite_deliveries");
pub(crate) const ROOM_ACCOUNT_AUTHORITY_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_account_authority_state");
pub(crate) const ROOM_ACCOUNT_AUTHORITY_GOVERNANCE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_account_authority_governance");
pub(crate) const ROOM_ACCOUNT_AUTHORITY_MANIFESTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_account_authority_manifests");
pub(crate) const ROOM_DEVICE_ROUTES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_device_routes");
pub(crate) const CONTENT_TRANSFERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_transfers");
pub(crate) const CONTENT_PINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("content_pins");
pub(crate) const CONTENT_LEASES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_leases");
pub(crate) const CONTENT_QUARANTINES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_quarantines");
pub(crate) const CONTENT_PROVIDER_BOOKS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_provider_books");
pub(crate) const ROOM_ATTACHMENT_PROVIDER_BOOK_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_attachment_provider_book_index");
pub(crate) const CONTENT_RESOURCE_POLICY: TableDefinition<&str, &[u8]> =
    TableDefinition::new("content_resource_policy");
pub(crate) const PHYSICAL_BLOB_RECORDS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::RECORDS;
pub(crate) const PHYSICAL_BLOB_OWNERS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::OWNERS;
pub(crate) const PHYSICAL_BLOB_LEASES: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::LEASES;
pub(crate) const PHYSICAL_BLOB_GC_CLAIMS: TableDefinition<&[u8], &[u8]> =
    crate::physical_blobs::GC_CLAIMS;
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
pub(crate) const SPACE_READ_MARKERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_read_markers");
pub(crate) const SPACE_ATTACHMENT_RECORDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_records");
pub(crate) const SPACE_ATTACHMENT_HASH_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_hash_index");
pub(crate) const SPACE_ATTACHMENT_MESSAGE_INDEX: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_message_index");
pub(crate) const SPACE_ATTACHMENT_PREPARATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_preparations");
pub(crate) const SPACE_ATTACHMENT_ACCEPTED_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_accepted_grants");
pub(crate) const SPACE_ATTACHMENT_KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_key_grants");
pub(crate) const SPACE_ATTACHMENT_PUBLICATION_GROUPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_publication_groups");
pub(crate) const SPACE_ATTACHMENT_PUBLICATION_MESSAGES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_publication_messages");
pub(crate) const SPACE_ATTACHMENT_PUBLICATION_PREPARATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_publication_preparations");
pub(crate) const SPACE_ATTACHMENT_RECOVERY_CURSORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("space_attachment_recovery_cursors");

pub(crate) const REPOSITORY_TABLES: [TableDefinition<&[u8], &[u8]>; 41] = [
    ROOM_SCOPED_DURABLE_OPERATIONS,
    ROOM_SCOPED_DURABLE_DOCUMENTS,
    ROOM_SCOPED_DURABLE_DOCUMENT_INDEX,
    ROOM_SCOPED_CHECKPOINT_ACCEPTED,
    ROOM_SCOPED_CHECKPOINT_TIPS,
    ROOM_SCOPED_ADMISSION_SCOPES,
    ROOM_SCOPED_ADMISSION_HEADS,
    ROOM_SCOPED_ADMISSION_OBJECTS,
    ROOM_SCOPED_ADMISSION_KEY_GRANTS,
    ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS,
    ROOM_SCOPED_ADMISSION_EPOCH_KEYS,
    ROOM_SCOPED_ADMISSION_EPOCH_ANNOUNCEMENTS,
    MANIFEST_STATE,
    MANIFEST_CANDIDATE_STATE,
    DOCUMENT_ACCOUNT_STATE,
    RELATIONSHIP_EVENTS,
    RELATIONSHIP_LANE_INDEX,
    RELATIONSHIP_LANE_REDUCTION,
    RELATIONSHIP_LANE_QUARANTINE,
    RELATIONSHIP_SELECTOR_QUARANTINE,
    RELATIONSHIP_QUARANTINE_FRONTIER,
    RELATIONSHIP_USAGE,
    RELATIONSHIP_PEER_RESERVATIONS,
    RELATIONSHIP_DIRECTORY_USAGE,
    RELATIONSHIP_PUBLICATION,
    RELATIONSHIP_EVENT_PUBLICATION,
    RELATIONSHIP_STAGING,
    ACCOUNT_VIEW_CHECKPOINTS,
    ACCOUNT_VIEW_VALIDATED_EVIDENCE,
    ACTIVITY_RETENTION_READY,
    PEER_GOVERNANCE_EVIDENCE,
    PEER_GOVERNANCE_FRONTIER,
    PEER_GOVERNANCE_REFRESH,
    PEER_GOVERNANCE_STAGING,
    PEER_GOVERNANCE_USAGE,
    PEER_GOVERNANCE_DIRECTORY_USAGE,
    HUB_CARD_CURRENT,
    ROOM_ACCOUNT_AUTHORITY_STATE,
    ROOM_ACCOUNT_AUTHORITY_GOVERNANCE,
    ROOM_ACCOUNT_AUTHORITY_MANIFESTS,
    ROOM_DEVICE_ROUTES,
];

pub(crate) const TABLE_NAMES: [&str; 179] = [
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
    "room_scoped_admission_key_grants",
    "room_scoped_admission_grant_sequence",
    "room_scoped_admission_revision",
    "room_scoped_admission_epoch_key_grants",
    "room_scoped_admission_epoch_keys",
    "room_scoped_admission_epoch_announcements",
    "room_scoped_read_markers",
    "room_scoped_join_requests",
    "meta",
    "local_source_log",
    "local_source_heads",
    "local_source_usage",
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
    "packet_allocators",
    "packet_nonces",
    "packet_sequences",
    "packet_evidence_usage",
    "inbox",
    "inbox_usage",
    "inbox_processing",
    "inbox_compaction",
    "replay",
    "replay_bindings",
    "replay_usage",
    "receipt_allocators",
    "inbox_receipts",
    "outbox_receipts",
    "documents",
    "document_account_state",
    "document_recovery",
    "checkpoints",
    "peer_sync_states",
    "local_diagnostics",
    "local_diagnostic_allocators",
    "profile_cache",
    "profile_search_index",
    "activity_publications",
    "activity_retention_ready",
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
    "relationship_directory_usage",
    "relationship_publication",
    "relationship_event_publication",
    "relationship_staging",
    "account_view_checkpoints",
    "account_view_validated_evidence",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_governance_directory_usage",
    "hub_card_current",
    "room_core",
    "room_core_generations",
    "room_sibling_bootstrap_completions",
    "room_joined_bootstrap_provider_completions",
    "room_branding_records",
    "room_member_profile_cards",
    "room_freeze_openings",
    "room_genesis_freeze_openings",
    "room_channel_index",
    "room_retention",
    "room_retention_pending",
    "room_retention_quarantine",
    "room_segment",
    "room_peer_sync_states",
    "room_provider_books",
    "room_branding_provider_books",
    "room_network_health",
    "room_durability_books",
    "room_outbox",
    "room_join_requests",
    "room_join_grants",
    "room_join_grant_commitments",
    "room_join_grant_intents",
    "room_open_join_results",
    "room_open_join_attempt_rows",
    "room_open_join_attempt_tuples",
    "room_open_join_attempt_usage",
    "room_approval_join_attempt_rows",
    "room_approval_join_attempt_tuples",
    "room_approval_join_attempt_usage",
    "room_join_intake_rows",
    "room_join_intake_tuples",
    "room_join_intake_room_page",
    "room_join_intake_pending_room_page",
    "room_join_intake_pending_room_count",
    "room_join_intake_pending_room_epoch",
    "room_join_intake_pending_link_count",
    "room_join_intake_expiry",
    "room_join_intake_authorities",
    "room_join_intake_usage",
    "room_approval_bootstrap_intents",
    "room_terminal_governance_notices",
    "room_terminal_governance_obligations",
    "room_terminal_governance_frozen_core",
    "room_terminal_governance_acceptance_outbox",
    "room_invite_deliveries",
    "room_account_authority_state",
    "room_account_authority_governance",
    "room_account_authority_manifests",
    "room_device_routes",
    "content_transfers",
    "content_pins",
    "content_leases",
    "content_quarantines",
    "content_provider_books",
    "room_attachment_provider_book_index",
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
    "space_read_markers",
    "space_attachment_records",
    "space_attachment_hash_index",
    "space_attachment_message_index",
    "space_attachment_preparations",
    "space_attachment_accepted_grants",
    "space_attachment_key_grants",
    "space_attachment_publication_groups",
    "space_attachment_publication_messages",
    "space_attachment_publication_preparations",
    "space_attachment_recovery_cursors",
];

pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";
