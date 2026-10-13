use std::collections::BTreeSet;

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableHandle};

use crate::{StoreError, StoreResult, repository_usage, schema};

/// Schema 106: empty inactive known-target DM-reaction winner table.
/// Production recognition waits for pending-change/history/audit integration.
/// Schema 105 (P-ACCOUNT-BACKUP): empty own-version reservation/observation table.
/// No snapshot, trust grant or existing account state is changed by migration.
/// Schema 102 (R01): independent receipt retention metadata, lazily indexed in bounded batches.
/// Schema 101 (R-PAIR-5): sealed pending restore journal, empty; migration authorizes no device.
/// Schema 100 (MC2): optional bounded member-count cache rows; starts empty and never
/// scans history or changes governance standings while opening a store.
/// Schema 99 (ADR 0056 rule 3): copied-tombstone conversation/time order and counts; legacy
/// rows are indexed later in durable batches of at most 512 rows, never during schema open.
/// Schema 98 (MD5, ADR 0056 rule 1): the per-conversation incoming tip table, empty; step 97's
/// eager legacy-watermark backfill is gone, and a store with history marks its tips lazily.
/// Schema 97 (MD5): additive read/clear conversation watermarks and trusted copied tombstones;
/// legacy read cursors and archive encodings remain intact.
/// Schema 96 (P-RANGED-HISTORY part 1): the floor each writer-lane chain is held from, empty:
/// every chain stored so far is held from position 1.
/// Schema 95 (P-NO-CAPS D2): the block index, filled from the blocked contacts of the stored
/// account view checkpoints.
/// Schema 94 (P-SPACE-CHECKPOINTS SC4b): the stubs of governance records pruned below a final
/// checkpoint, empty until one is pruned.
/// Schema 93 (P-ACCOUNT-LOG AL3): the account source signatures this device
/// verified, empty, so the next rebuild checks each signature once more.
/// Schema 92 (P-FORWARD-COMPAT D9): what this build received but could not apply, empty.
/// Schema 91 (P-SPACE-CHECKPOINTS SC4): the checkpoint attestations this device keeps, empty.
/// Schema 90 (P-SPACE-CHECKPOINTS SC2): each stored governance checkpoint's verified
/// recomputation, empty until a checkpoint is stored.
/// Schema 89 (P-KEY-BUNDLE KB3): this device's own key bundle parts, the bundles it holds as
/// sealer or custodian, and the index of sealed keys that carry a history key, all empty.
/// Schema 88 (P2.1, ADR 0057 D10): the mentions the decrypt worker finds, and each local
/// account's unread count per channel, both filled as content arrives.
/// Schema 87 (P1.3: A-6, A-9): the pin rows' byte total, the content leases by content and by
/// expiry, and the outbox's pending deliveries by route, derived once from the rows they index;
/// the retired content-transfer table goes.
/// Schema 86 (P-ACCOUNT-LOG AL5-lite): the local source log replaces the retired activity
/// operations an account checkpoint covers with their pruned links, behind a cursor per
/// selector.
/// Schema 85 (P-PRESENCE-SCALE): the member card names its photo by hash and the presence state
/// ends in an extension region, so the stored cards and last-seen rows -- caches of other
/// members' signed states -- go, and each card's names row is kept beside it.
/// Schema 84 (P-SPACE-AUTHZ): each writer lane chain's anchors, empty until an anchored operation
/// is stored.
/// Schema 83 (P-ACCOUNT-LOG AL2 cleanup): activity retention left with the signed activity,
/// and with it the activity-retention Ready table.
/// Schema 82 (P2.3, ADR 0057 D1): Space traffic left the hosted mailbox, and with it the seven
/// room-scoped Space mailbox intake, fan-out and cancel tables.
/// Schema 81 (P-ACCOUNT-LOG AL1, AL2): each account's account-view evidence revision replaces
/// the validated evidence token, and the local packet-activity index replaces the activity
/// publication queue, filled from the stored outbox deliveries and inbox receipts.
/// Schema 80 (R-FRIEND-5, R-STORE-5): every queued activity publication carries its insertion
/// order, and each device selector a usage row and an order index, so the queue is counted
/// without a scan and drops its oldest record when full.
/// Schema 79 (R-SYNC-6): peer governance records when each pair was last used, so a full room
/// budget evicts the least recently used closure.
/// Schema 78 (R-DELIV-1): the outbox indexes its terminal deliveries by terminal time.
/// Schema 77 (R-STORE-1, R-FRIEND-3): the message archive keeps all history and gains its stored
/// DM file audience, own-message floors and quarantine. Schema 76 (P-MULTI-DEVICE-DM, MD2a)
/// added its timeline, DM history log, sibling cursors, edit overlays, tombstones and pending
/// edits and deletes. All migrate in place (`MIGRATIONS`). A store at any version without a
/// migration step to the current one is refused, never reset.
/// Schema117: local history-window and backfill-cursor tables, initially empty.
/// Migration preserves all source, lane floors and existing local preferences.
/// Schema 118: the exact owner-locator reverse index replaces the Bloom-paged one of schema
/// 110, which is dropped unread; a store holding owner rows builds it after the open.
/// Schema 119 (R01): the replay bindings in store-wide admission order, so the oldest go past
/// the global bound; the step orders a store's existing bindings once, in key order.
/// Schema 120 (P-ACCOUNT-BACKUP): the backup-file adoption journal, backup trust statements,
/// copies held for trusted friends with their metadata, and own holders' possession checks,
/// all empty. The step reads no existing row and grants no trust.
/// Schema 121 (6e E1): this device's own join link keys, each a link seed sealed to the
/// device's own key, empty. The step reads no existing row.
/// Schema 122 (P-ACCOUNT-BACKUP restore locators): the restore rendezvous grants friends gave
/// this account and the contacts this device sent its own grant to, both empty. The step reads
/// no existing row.
/// Schema 124 (BE-02): the pins by refresh time and by ciphertext hash, and the physical records
/// by collection time, derived once from the pin and record rows, so a collection reads only
/// the rows it concerns.
/// Schema 125 (FE-02): this device's unsent messages, their request index and the newest send
/// receipts, all empty. The step reads no existing row.
/// Schema 126 (P-SIBLING-MAILBOX-CARRIER): the sibling mailbox carrier's intents by history log
/// subject and by history log sequence, both empty. The step reads no existing row.
pub const CURRENT_SCHEMA_VERSION: u64 = 126;

/// One forward step from schema `from` to `from + 1`, applied in place at open in one committed
/// write, so a failed step leaves the store at `from` and the next open tries again.
struct Migration {
    from: u64,
    /// Tables the step creates; the store at `from` holds none of them.
    added_tables: &'static [&'static str],
    /// Tables the step deletes after `apply`; the store at `from + 1` holds none of them.
    removed_tables: &'static [&'static str],
    apply: fn(&redb::WriteTransaction) -> StoreResult<()>,
}

/// Two of the activity publication queue's tables, which schema 80 added and schema 81 removed.
const ACTIVITY_PUBLICATION_USAGE: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("activity_publication_usage");
const ACTIVITY_PUBLICATION_ORDER: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("activity_publication_order");
/// The owner-locator index schema 110 added and schema 118 removed.
const PHYSICAL_OWNER_LOCATORS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_owner_locators");

static MIGRATIONS: [Migration; 51] = [
    Migration {
        from: 75,
        added_tables: &[
            "message_archive_timeline",
            "message_archive_log",
            "message_archive_log_meta",
            "message_archive_cursors",
            "message_archive_edits",
            "message_archive_tombstones",
            "message_archive_pending",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_76_in_write,
    },
    Migration {
        from: 76,
        added_tables: &[
            "message_archive_attachments",
            "message_archive_own_floors",
            "message_archive_quarantine",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_77_in_write,
    },
    Migration {
        from: 77,
        added_tables: &["outbox_terminal_index"],
        removed_tables: &[],
        apply: crate::outbox::migrate_to_78_in_write,
    },
    // Every existing pair starts with no tick, which counts as the oldest.
    Migration {
        from: 78,
        added_tables: &["peer_governance_room_recency"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
            Ok(())
        },
    },
    // The queue these tables indexed is dropped by the next step, so they start empty.
    Migration {
        from: 79,
        added_tables: &["activity_publication_usage", "activity_publication_order"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(ACTIVITY_PUBLICATION_USAGE)?;
            write.open_table(ACTIVITY_PUBLICATION_ORDER)?;
            Ok(())
        },
    },
    // Stored checkpoints are derived and were current by a token schema 81 no longer keeps, so
    // they go and the first read of each view rebuilds it once; every revision starts at zero.
    // The queued activity publications lose nothing: their facts are the outbox and inbox rows
    // the index is filled from, and the signed activity operations stay where they are.
    Migration {
        from: 80,
        added_tables: &["account_evidence_revision", "local_packet_activity"],
        removed_tables: &[
            "account_view_validated_evidence",
            "activity_publications",
            "activity_publication_usage",
            "activity_publication_order",
        ],
        apply: |write| {
            write
                .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
                .retain(|_, _| false)?;
            write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
            crate::local_packet_activity::backfill_in_write(write)
        },
    },
    // What the Space mailbox tables held reaches members over their sessions and from peers;
    // nothing else changes.
    Migration {
        from: 81,
        added_tables: &[],
        removed_tables: &[
            "room_scoped_mailbox_intake",
            "room_scoped_mailbox_fanout_queue",
            "room_scoped_mailbox_fanout_lanes",
            "room_scoped_mailbox_fanout_handle_key",
            "room_scoped_mailbox_cancel_lanes",
            "room_scoped_mailbox_cancel_recipients",
            "room_scoped_mailbox_cancel_pending",
        ],
        apply: |_| Ok(()),
    },
    // No activity document was ever retired, so nothing moves. Stored checkpoints are derived
    // and their encoding lost the activity fields, so they go and the first read of each view
    // rebuilds it once.
    Migration {
        from: 82,
        added_tables: &[],
        removed_tables: &["activity_retention_ready"],
        apply: |write| {
            write
                .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
                .retain(|_, _| false)?;
            Ok(())
        },
    },
    // No lane holds an anchored operation yet, so the new table starts empty and nothing is
    // judged again.
    Migration {
        from: 83,
        added_tables: &["room_scoped_lane_anchors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_LANE_ANCHORS)?;
            Ok(())
        },
    },
    // The stored cards and last-seen rows are caches of other members' signed cards and states,
    // whose shapes changed: they go, and members' devices send them again. Nothing else moves.
    Migration {
        from: 84,
        added_tables: &["room_scoped_member_names"],
        removed_tables: &[],
        apply: |write| {
            write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?
                .retain(|_, _| false)?;
            write
                .open_table(schema::ROOM_SCOPED_LAST_SEEN)?
                .retain(|_, _| false)?;
            write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
            Ok(())
        },
    },
    // No checkpoint exists yet, so no selector has started pruning.
    Migration {
        from: 85,
        added_tables: &["local_source_prune_cursors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::LOCAL_SOURCE_PRUNE_CURSORS)?;
            Ok(())
        },
    },
    // Derived from the pin, lease and outbox rows; a row that does not decode is skipped and left
    // to its table's audit. The transfer rows belonged to the retired content-offer protocol: no
    // feature reads them, and the pin references they held stay with their pins.
    Migration {
        from: 86,
        added_tables: &[
            "content_pin_usage",
            "content_lease_contents",
            "content_lease_expiries",
            "outbox_pending_routes",
        ],
        removed_tables: &["content_transfers"],
        apply: |write| {
            crate::pins::persistence::fill_derived_rows(write)?;
            crate::outbox::migrate_to_87_in_write(write)
        },
    },
    // Both start empty: an unread badge counts from the timeline until its channel's next stored
    // create writes its counter, and a mention is found as the worker next derives its message.
    Migration {
        from: 87,
        added_tables: &["room_scoped_mentions", "room_scoped_unread_counters"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_MENTIONS)?;
            write.open_table(schema::ROOM_SCOPED_UNREAD_COUNTERS)?;
            Ok(())
        },
    },
    // All start empty: no stored seal carries a history key, and no bundle existed before.
    Migration {
        from: 88,
        added_tables: &[
            "room_scoped_key_history_grants",
            "room_scoped_key_parts",
            "room_scoped_key_bundles",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_KEY_HISTORY_GRANTS)?;
            write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
            write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            Ok(())
        },
    },
    // Starts empty: no checkpoint was stored before.
    Migration {
        from: 89,
        added_tables: &["room_scoped_gov_checkpoints"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_GOV_CHECKPOINTS)?;
            Ok(())
        },
    },
    // Starts empty: no device attested a checkpoint before.
    Migration {
        from: 90,
        added_tables: &["room_scoped_gov_attestations"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_GOV_ATTESTATIONS)?;
            Ok(())
        },
    },
    // Starts empty: no build parked anything before.
    Migration {
        from: 91,
        added_tables: &["parked_unknown"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::PARKED_UNKNOWN)?;
            Ok(())
        },
    },
    // Starts empty: a cache the next rebuild fills.
    Migration {
        from: 92,
        added_tables: &["account_verified_signatures"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ACCOUNT_VERIFIED_SIGNATURES)?;
            Ok(())
        },
    },
    // Starts empty: nothing was pruned before.
    Migration {
        from: 93,
        added_tables: &["room_scoped_gov_stubs"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_GOV_STUBS)?;
            Ok(())
        },
    },
    // Filled from the checkpoints stored now, whose contacts still hold every block.
    Migration {
        from: 94,
        added_tables: &["account_blocks"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ACCOUNT_BLOCKS)?;
            crate::account_blocks::fill_from_checkpoints_in_write(write)
        },
    },
    // Starts empty: every chain stored so far is held from its start.
    Migration {
        from: 95,
        added_tables: &["room_scoped_lane_floors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
            Ok(())
        },
    },
    Migration {
        from: 96,
        added_tables: &[
            "message_archive_read_through_ms",
            "message_archive_clear_through_ms",
            "message_archive_copied_tombstones",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_97_in_write,
    },
    // Starts empty; a store with history marks its tips lazily (ADR 0056 rule 6: no record
    // work at open), so the step only notes whether older conversations exist.
    Migration {
        from: 97,
        added_tables: &["message_archive_incoming_tips"],
        removed_tables: &[],
        apply: crate::message_archive::mark_legacy_incoming_tips_in_write,
    },
    Migration {
        from: 98,
        added_tables: &[
            "message_archive_copied_order",
            "message_archive_copied_counts",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_99_in_write,
    },
    Migration {
        from: 99,
        added_tables: &["room_scoped_gov_member_counts"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_GOV_MEMBER_COUNTS)?;
            Ok(())
        },
    },
    Migration {
        from: 100,
        added_tables: &["pending_account_restore"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
            Ok(())
        },
    },
    Migration {
        from: 101,
        added_tables: &["inbox_retention"],
        removed_tables: &[],
        apply: |write| {
            crate::inbox::retention::initialize_in_write(write, false)?;
            crate::inbox::usage::initialize_or_repair_usage_in_write(write, false)
        },
    },
    Migration {
        from: 102,
        added_tables: &[
            "relationship_retirements",
            "relationship_retirement_usage",
            "relationship_inbound_order",
            "relationship_inbound_order_peers",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::RELATIONSHIP_RETIREMENTS)?;
            write.open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?;
            write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
            write.open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?;
            Ok(())
        },
    },
    // M2: owner code4 retains scoped mirror copies. There is no new table or
    // row rewrite; older binaries must refuse rather than misread this kind.
    Migration {
        from: 103,
        added_tables: &[],
        removed_tables: &[],
        apply: |_| Ok(()),
    },
    Migration {
        from: 104,
        added_tables: &["own_account_backup_versions"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
            Ok(())
        },
    },
    Migration {
        from: 105,
        added_tables: &["message_archive_reactions"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
            Ok(())
        },
    },
    // Empty metadata only; explicit preparation retains origins without startup scans.
    Migration {
        from: 106,
        added_tables: &["document_origin_descriptors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)?;
            Ok(())
        },
    },
    // Apply only after schema106 reactions and107 origins. Empty local metadata,
    // no history scan or authority changes during open.
    Migration {
        from: 107,
        added_tables: &[
            "mirror_room_progress",
            "mirror_room_interests",
            "mirror_content_interests",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
            write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
            write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
            crate::mirror_bookkeeping::initialize_in_write(write)
        },
    },
    //109: bounded guard metadata only. Old108 had no guarded producer.
    // Preserve epochs/interests/custody and existing valid fence bytes; poison
    // malformed fence without resetting it or refusing ordinary startup.
    Migration {
        from: 108,
        added_tables: &[],
        removed_tables: &[],
        apply: crate::mirror_bookkeeping::custody_guard::initialize_fence_upgrade_in_write,
    },
    Migration {
        from: 109,
        added_tables: &["physical_owner_locators"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(PHYSICAL_OWNER_LOCATORS)?;
            Ok(())
        },
    },
    //111: local reaction binding v2 and shared pending kind3; no wire changes.
    Migration {
        from: 110,
        added_tables: &[],
        removed_tables: &[],
        apply: |_| Ok(()),
    },
    //112: marker only. Legacy room counters require bounded explicit bootstrap.
    Migration {
        from: 111,
        added_tables: &[],
        removed_tables: &[],
        apply: crate::mirror_bookkeeping::custody_guard::initialize_room_fence_format_in_write,
    },
    //113: bounded governance-only stamp metadata, no room/history scan.
    Migration {
        from: 112,
        added_tables: &[],
        removed_tables: &[],
        apply: crate::mirror_bookkeeping::governance_fence::initialize_in_write,
    },
    //114: an empty derived work table. Legacy discovery is deferred and paged.
    Migration {
        from: 113,
        added_tables: &["message_archive_pending_cleanup"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)?;
            Ok(())
        },
    },
    Migration {
        from: 114,
        added_tables: &[],
        removed_tables: &[],
        apply: |_| Ok(()),
    },
    //116: absent-only local V2 interest provenance marker. No existing row scan.
    Migration {
        from: 115,
        added_tables: &[],
        removed_tables: &[],
        apply: crate::mirror_bookkeeping::initialize_interest_provenance_in_write,
    },
    Migration {
        from: 116,
        added_tables: &["room_scoped_history_window", "room_scoped_backfill_cursors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
            write.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
            Ok(())
        },
    },
    // The old index is derived and never read here, so even corrupt rows go with it.
    Migration {
        from: 117,
        added_tables: &["physical_blob_owner_locators"],
        removed_tables: &["physical_owner_locators"],
        apply: crate::physical_blobs::owner_locator_index::initialize_in_write,
    },
    // Derived from the replay bindings, which are bounded per sender: one pass over them.
    Migration {
        from: 118,
        added_tables: &["replay_order"],
        removed_tables: &[],
        apply: crate::inbox::replay_order::initialize_or_repair_in_write,
    },
    Migration {
        from: 119,
        added_tables: &[
            "account_backup_adoptions",
            "backup_trust_records",
            "backup_held_copies",
            "backup_held_meta",
            "backup_holder_checks",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            write.open_table(schema::BACKUP_TRUST_RECORDS)?;
            write.open_table(schema::BACKUP_HELD_COPIES)?;
            write.open_table(schema::BACKUP_HELD_META)?;
            write.open_table(schema::BACKUP_HOLDER_CHECKS)?;
            Ok(())
        },
    },
    Migration {
        from: 120,
        added_tables: &["own_room_link_keys"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::OWN_ROOM_LINK_KEYS)?;
            Ok(())
        },
    },
    Migration {
        from: 121,
        added_tables: &[
            "restore_rendezvous_grants_held",
            "restore_rendezvous_grants_sent",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
            write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            Ok(())
        },
    },
    // 123: the blocks' interval history, empty. No checkpoint is read: the signed times live
    // in the policies, and the next view publication of each account fills its intervals.
    Migration {
        from: 122,
        added_tables: &["account_block_intervals"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
            Ok(())
        },
    },
    // 124: derived from the pin and record rows, one pass over each; a row that does not decode
    // gets no index row and is left to its table's audit, so the step never fails on it.
    Migration {
        from: 123,
        added_tables: &[
            "content_pin_due",
            "content_pin_hashes",
            "physical_blob_eligible",
        ],
        removed_tables: &[],
        apply: |write| {
            crate::pins::persistence::fill_pin_index_rows(write)?;
            crate::physical_blobs::gc::fill_eligible_rows(write)
        },
    },
    // 125: this device's unsent messages, empty; nothing existing is read.
    Migration {
        from: 124,
        added_tables: &[
            "pending_sends",
            "pending_send_requests",
            "pending_send_receipts",
        ],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::PENDING_SENDS)?;
            write.open_table(schema::PENDING_SEND_REQUESTS)?;
            write.open_table(schema::PENDING_SEND_RECEIPTS)?;
            Ok(())
        },
    },
    // 126: the sibling mailbox carrier's intents, empty; nothing existing is read. The carrier
    // key and revision counter are created by the first intent.
    Migration {
        from: 125,
        added_tables: &["dm_sibling_carrier", "dm_sibling_carrier_order"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::DM_SIBLING_CARRIER)?;
            write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
            Ok(())
        },
    },
];

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_MIGRATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next migration step on this thread fail before its commit.
#[cfg(test)]
pub(crate) fn fail_next_migration() {
    FAIL_NEXT_MIGRATION.with(|fail| fail.set(true));
}

/// Rewrites a store written by today's code into the shape of schema `version` for a migration
/// test: undoes the steps from `version` on, newest first, recreating (empty) every table one
/// removed and deleting every table one added, and stores `version`.
#[cfg(test)]
pub(crate) fn rewind_in_write(write: &redb::WriteTransaction, version: u64) {
    let found = write
        .open_table(schema::META)
        .unwrap()
        .get(schema::SCHEMA_VERSION_KEY)
        .unwrap()
        .unwrap()
        .value();
    for migration in MIGRATIONS
        .iter()
        .rev()
        .filter(|migration| migration.from >= version && migration.from < found)
    {
        for name in migration.removed_tables {
            write
                .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap();
        }
        for name in migration.added_tables {
            assert!(
                write
                    .delete_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))
                    .unwrap()
            );
        }
    }
    write
        .open_table(schema::META)
        .unwrap()
        .insert(schema::SCHEMA_VERSION_KEY, version)
        .unwrap();
}

pub(crate) fn initialize(database: &redb::Database) -> StoreResult<()> {
    repair_missing_schema_114_cleanup(database)?;
    migrate(database)?;
    let fresh = require_current_table_set(database)?;
    if !fresh {
        let found = read_version(database)?;
        if found != CURRENT_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
    }

    let mut write = database.begin_write()?;
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    open_current_tables(&write)?;

    // R-STORE-3 phase 2: an existing store's derived inbox and source rows are checked, and
    // rebuilt when wrong, by the deferred audits after the open; the open never reads history.
    // A fresh store's source log is empty, so it has no source usage rows to write.
    if fresh {
        rebuild_inbox_derived_rows_in_write(&write, true)?;
    }
    crate::inbox::retention::initialize_in_write(&write, fresh)?;
    crate::mailbox_receipt_obligation::initialize_in_write(&write, fresh)?;
    initialize_repository_usage(&write, fresh)?;
    crate::pairing_bootstrap::state::initialize_in_write(&write, fresh)?;
    if fresh {
        crate::message_archive::initialize_in_write(&write)?;
        crate::mirror_bookkeeping::initialize_in_write(&write)?;
        crate::mirror_bookkeeping::initialize_interest_provenance_in_write(&write)?;
        crate::physical_blobs::owner_locator_index::initialize_in_write(&write)?;
    }
    if fresh {
        write.open_table(schema::OUTBOX_USAGE)?.insert(
            "pending",
            &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        )?;
        write
            .open_table(schema::PACKET_EVIDENCE_USAGE)?
            .insert("count", &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0][..])?;
        write
            .open_table(schema::META)?
            .insert(schema::SCHEMA_VERSION_KEY, CURRENT_SCHEMA_VERSION)?;
    }
    write.commit()?;
    Ok(())
}

fn open_current_tables(write: &redb::WriteTransaction) -> StoreResult<()> {
    open_tables_kept_since_114(write)?;
    write.open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?;
    write.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
    write.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
    write.open_table(schema::REPLAY_ORDER)?;
    write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
    write.open_table(schema::BACKUP_TRUST_RECORDS)?;
    write.open_table(schema::BACKUP_HELD_COPIES)?;
    write.open_table(schema::BACKUP_HELD_META)?;
    write.open_table(schema::BACKUP_HOLDER_CHECKS)?;
    write.open_table(schema::OWN_ROOM_LINK_KEYS)?;
    write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
    write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
    write.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
    write.open_table(schema::CONTENT_PIN_DUE)?;
    write.open_table(schema::CONTENT_PIN_HASHES)?;
    write.open_table(schema::PHYSICAL_BLOB_ELIGIBLE)?;
    write.open_table(schema::PENDING_SENDS)?;
    write.open_table(schema::PENDING_SEND_REQUESTS)?;
    write.open_table(schema::PENDING_SEND_RECEIPTS)?;
    write.open_table(schema::DM_SIBLING_CARRIER)?;
    write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
    Ok(())
}

// The exact201 typed definitions shared by schemas 114 to 116. Historical
// cleanup repair must not create a future table while checking their types.
fn open_schema_114_tables(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(PHYSICAL_OWNER_LOCATORS)?;
    open_tables_kept_since_114(write)
}

// The schema 114 tables every later schema keeps.
fn open_tables_kept_since_114(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
    write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
    write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
    write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
    write.open_table(schema::ROOM_SUPPORT_MARKERS)?;
    write.open_table(schema::ROOM_SUPPORT_PAGES)?;
    write.open_table(schema::ROOM_SUPPORT_OPERATIONS)?;
    write.open_table(schema::ROOM_SUPPORT_DOCUMENTS)?;
    write.open_table(schema::ROOM_SUPPORT_SELECTORS)?;
    write.open_table(schema::ROOM_SUPPORT_TREE_BRANCHES)?;
    write.open_table(schema::ROOM_SUPPORT_TREE_LEAVES)?;
    write.open_table(schema::META)?;
    write.open_table(schema::LOCAL_SOURCE_LOG)?;
    write.open_table(schema::LOCAL_SOURCE_HEADS)?;
    write.open_table(schema::LOCAL_SOURCE_USAGE)?;
    write.open_table(schema::LOCAL_SOURCE_PRUNE_CURSORS)?;
    write.open_table(schema::GOVERNANCE)?;
    write.open_table(schema::GOVERNANCE_FRONTIER)?;
    write.open_table(schema::GOVERNANCE_REFERENCED)?;
    write.open_table(schema::MANIFESTS)?;
    write.open_table(schema::MANIFEST_CANDIDATES)?;
    write.open_table(schema::PAIRING_BOOTSTRAPS)?;
    write.open_table(schema::PAIRING_BOOTSTRAP_STATE)?;
    write.open_table(schema::PAIRING_CATCH_UP)?;
    write.open_table(schema::OUTBOX)?;
    write.open_table(schema::OUTBOX_REVISIONS)?;
    write.open_table(schema::OUTBOX_USAGE)?;
    write.open_table(schema::OUTBOX_ATTEMPTS)?;
    write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
    write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    write.open_table(schema::PACKET_ALLOCATORS)?;
    write.open_table(schema::PACKET_NONCES)?;
    write.open_table(schema::PACKET_SEQUENCES)?;
    write.open_table(schema::PACKET_EVIDENCE_USAGE)?;
    write.open_table(schema::INBOX)?;
    write.open_table(schema::INBOX_USAGE)?;
    write.open_table(schema::INBOX_RETENTION)?;
    write.open_table(schema::INBOX_PROCESSING)?;
    write.open_table(schema::INBOX_COMPACTION)?;
    write.open_table(schema::REPLAY)?;
    write.open_table(schema::REPLAY_BINDINGS)?;
    write.open_table(schema::REPLAY_USAGE)?;
    write.open_table(schema::RECEIPT_ALLOCATORS)?;
    write.open_table(schema::INBOX_RECEIPTS)?;
    write.open_table(schema::OUTBOX_RECEIPTS)?;
    write.open_table(schema::DOCUMENTS)?;
    write.open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)?;
    write.open_table(schema::DOCUMENT_RECOVERY)?;
    write.open_table(schema::CHECKPOINTS)?;
    write.open_table(schema::PEER_SYNC_STATES)?;
    write.open_table(schema::LOCAL_DIAGNOSTICS)?;
    write.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
    write.open_table(schema::PROFILE_CACHE)?;
    write.open_table(schema::PROFILE_SEARCH_INDEX)?;
    write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
    write.open_table(schema::DEVICE_ROUTES)?;
    write.open_table(schema::HUB_CARDS)?;
    write.open_table(schema::LOCAL_MAILBOX_ROUTES)?;
    write.open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)?;
    write.open_table(schema::MAILBOX_TERMINAL)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATIONS)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_USAGE)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_EXPIRY)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_SENDERS)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_DUE)?;
    for definition in schema::REPOSITORY_TABLES {
        write.open_table(definition)?;
    }
    write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
    write.open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)?;
    write.open_table(schema::CONTENT_PINS)?;
    write.open_table(schema::CONTENT_LEASES)?;
    write.open_table(schema::CONTENT_PIN_USAGE)?;
    write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    write.open_table(schema::CONTENT_QUARANTINES)?;
    write.open_table(schema::CONTENT_PROVIDER_BOOKS)?;
    write.open_table(schema::CONTENT_RESOURCE_POLICY)?;
    write.open_table(schema::PHYSICAL_BLOB_RECORDS)?;
    write.open_table(schema::PHYSICAL_BLOB_OWNERS)?;
    write.open_table(schema::PHYSICAL_BLOB_LEASES)?;
    write.open_table(schema::PHYSICAL_BLOB_GC_CLAIMS)?;
    write.open_table(schema::STREAM_SESSIONS)?;
    write.open_table(schema::STREAM_RESUME_STATE)?;
    write.open_table(schema::STREAM_RESUME_TICKETS)?;
    write.open_table(schema::AUDIO_SESSIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CURSORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)?;
    write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
    write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
    write.open_table(schema::ROOM_SCOPED_AUTHOR_CHAIN_TIPS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_CACHE)?;
    write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
    write.open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)?;
    write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
    write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
    write.open_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_POSITIONS)?;
    write.open_table(schema::ROOM_SCOPED_CONTENT)?;
    write.open_table(schema::ROOM_SCOPED_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_HELD_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_LANES)?;
    write.open_table(schema::ROOM_SCOPED_TIMELINE)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGES)?;
    write.open_table(schema::ROOM_SCOPED_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGE_IDS)?;
    write.open_table(schema::ROOM_SCOPED_EPOCH_CONTENT)?;
    write.open_table(schema::ROOM_SCOPED_KEY_GRANTS)?;
    write.open_table(schema::ROOM_SCOPED_SEAL_RECIPIENTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_HISTORY_GRANTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
    write.open_table(schema::ROOM_SCOPED_FINGERPRINTS)?;
    write.open_table(schema::ROOM_SCOPED_SCOPE_REVISION)?;
    write.open_table(schema::ROOM_SCOPED_FALLOUT)?;
    write.open_table(schema::ROOM_SCOPED_INDEX_META)?;
    write.open_table(schema::ROOM_SCOPED_LOSS_SNAPSHOTS)?;
    write.open_table(schema::ROOM_SCOPED_REFUSALS)?;
    write.open_table(schema::ROOM_SCOPED_LATE_UNREAD)?;
    write.open_table(schema::ROOM_SCOPED_DECRYPT_QUEUE)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_WINNERS)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_CHIPS)?;
    write.open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGE_PAYLOAD_REFS)?;
    write.open_table(schema::ROOM_SCOPED_OBJECTLESS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_RECORDS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_POSITIONS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_SUBJECTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_DEPENDENTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_FRONTIERS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_LANE_ANCHORS)?;
    write.open_table(schema::ROOM_SCOPED_MENTIONS)?;
    write.open_table(schema::ROOM_SCOPED_UNREAD_COUNTERS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_CHECKPOINTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_MEMBER_COUNTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_ATTESTATIONS)?;
    write.open_table(schema::PARKED_UNKNOWN)?;
    write.open_table(schema::ACCOUNT_VERIFIED_SIGNATURES)?;
    write.open_table(schema::ROOM_SCOPED_GOV_STUBS)?;
    write.open_table(schema::ACCOUNT_BLOCKS)?;
    write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    Ok(())
}

/// The original 113 -> 114 step could commit version 114 without creating its
/// sole empty derived table. Repair only that exact published shape, before
/// migration so a future schema can also upgrade it. No source row is inspected,
/// rewritten, or reset. Every other table-name/metadata mismatch remains strict.
fn repair_missing_schema_114_cleanup(database: &redb::Database) -> StoreResult<()> {
    let index = MIGRATIONS
        .iter()
        .position(|step| step.from == 113)
        .ok_or(StoreError::Corrupt("schema 114 migration is missing"))?;
    let expected = tables_before(index);
    {
        let read = database.begin_read()?;
        let found = read
            .list_tables()?
            .take(expected.len() + 1)
            .map(|table| table.name().to_owned())
            .collect::<BTreeSet<_>>();
        if found != expected {
            return Ok(());
        }
        let meta = read.open_table(schema::META)?;
        if meta.len()? != 1 || meta.get(schema::SCHEMA_VERSION_KEY)?.map(|v| v.value()) != Some(114)
        {
            return Ok(());
        }
    }
    let mut write = database.begin_write()?;
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    let found = write
        .list_tables()?
        .take(expected.len() + 1)
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if found != expected {
        return Err(StoreError::TableSetMismatch);
    }
    {
        let meta = write.open_table(schema::META)?;
        if meta.len()? != 1 || meta.get(schema::SCHEMA_VERSION_KEY)?.map(|v| v.value()) != Some(114)
        {
            return Err(StoreError::TableSetMismatch);
        }
    }
    write.open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)?;
    let mut repaired_names = expected.clone();
    repaired_names.insert(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP.name().to_owned());
    // This exact historical shape is independent of today's added tables.
    // Typed validation must roll back auxiliary creation before any later
    // migration can commit. No future117 table is opened by this repair.
    if repaired_names != tables_before(index + 1) {
        return Err(StoreError::TableSetMismatch);
    }
    open_schema_114_tables(&write)?;
    #[cfg(test)]
    if FAIL_NEXT_MIGRATION.with(|fail| fail.replace(false)) {
        return Err(StoreError::Corrupt("injected auxiliary table repair fault"));
    }
    write.commit()?;
    Ok(())
}

/// Upgrades a store at a migratable version that holds exactly that version's table set, one
/// committed step at a time. Any other store is left untouched for the table-set and version
/// checks to judge.
fn migrate(database: &redb::Database) -> StoreResult<()> {
    while let Some(migration) = pending_migration(database)? {
        let mut write = database.begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        (migration.apply)(&write)?;
        for name in migration.removed_tables {
            write.delete_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))?;
        }
        write
            .open_table(schema::META)?
            .insert(schema::SCHEMA_VERSION_KEY, migration.from + 1)?;
        #[cfg(test)]
        if FAIL_NEXT_MIGRATION.with(|fail| fail.replace(false)) {
            return Err(StoreError::Corrupt("injected migration fault"));
        }
        write.commit()?;
    }
    Ok(())
}

fn pending_migration(database: &redb::Database) -> StoreResult<Option<&'static Migration>> {
    let read = database.begin_read()?;
    let found = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if !found.contains(schema::META.name()) {
        return Ok(None);
    }
    let meta = read.open_table(schema::META)?;
    if meta.len()? != 1 {
        return Ok(None);
    }
    let Some(version) = meta
        .get(schema::SCHEMA_VERSION_KEY)?
        .map(|value| value.value())
    else {
        return Ok(None);
    };
    let Some(index) = MIGRATIONS
        .iter()
        .position(|migration| migration.from == version)
    else {
        return Ok(None);
    };
    Ok((found == tables_before(index)).then_some(&MIGRATIONS[index]))
}

/// The table set of the schema the step at `index` upgrades: today's, with the steps from
/// `index` on undone, newest first.
fn tables_before(index: usize) -> BTreeSet<String> {
    let mut tables = schema::TABLE_NAMES
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for migration in MIGRATIONS[index..].iter().rev() {
        tables.extend(
            migration
                .removed_tables
                .iter()
                .map(|name| (*name).to_owned()),
        );
        for name in migration.added_tables {
            tables.remove(*name);
        }
    }
    tables
}

/// Writes the directory usage rows of a fresh store. An existing store's rows are checked by
/// the relationship and peer-governance refresh audits after the open, which report a damaged
/// row instead of failing the open (R-STORE-3).
fn initialize_repository_usage(write: &redb::WriteTransaction, fresh: bool) -> StoreResult<()> {
    if !fresh {
        return Ok(());
    }
    let relationship = repository_usage::relationship_directory_zero()?;
    write
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            relationship.as_slice(),
        )?;
    let peer_governance = repository_usage::peer_governance_directory_zero()?;
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            peer_governance.as_slice(),
        )?;
    Ok(())
}

fn require_current_table_set(database: &redb::Database) -> StoreResult<bool> {
    let read = database.begin_read()?;
    let found = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if found.is_empty() {
        return Ok(true);
    }
    let expected = schema::TABLE_NAMES
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if found != expected {
        return Err(StoreError::TableSetMismatch);
    }
    Ok(false)
}

/// Rebuilds every row the inbox derives from its records: usage, replay usage, and the
/// processing and compaction indexes. For a fresh store, and for the deferred inbox repair.
pub(crate) fn rebuild_inbox_derived_rows_in_write(
    write: &redb::WriteTransaction,
    fresh: bool,
) -> StoreResult<()> {
    crate::inbox::usage::initialize_or_repair_usage_in_write(write, fresh)?;
    crate::inbox::replay_usage::initialize_or_repair_usage_in_write(write)?;
    crate::inbox::replay_order::initialize_or_repair_in_write(write)?;
    crate::inbox::processing_index::initialize_or_repair_processing_index_in_write(write, fresh)?;
    crate::inbox::compaction_index::initialize_or_repair_compaction_index_in_write(write)
}

pub(crate) fn read_version(database: &redb::Database) -> StoreResult<u64> {
    let read = database.begin_read()?;
    let meta = read.open_table(schema::META)?;
    if meta.len()? != 1 {
        return Err(StoreError::MissingSchema);
    }
    meta.get(schema::SCHEMA_VERSION_KEY)?
        .map(|version| version.value())
        .ok_or(StoreError::MissingSchema)
}

#[cfg(test)]
mod schema_114_cleanup_repair_tests {
    use super::*;
    use redb::ReadableTable;

    fn fixture() -> (tempfile::TempDir, redb::Database) {
        let dir = tempfile::tempdir().unwrap();
        let database = redb::Database::create(dir.path().join("hub.redb")).unwrap();
        initialize(&database).unwrap();
        let mut key = [2_u8; 73];
        key[0] = 1;
        let original = b"\0\0\0\x01 exact original parked envelope bytes";
        let write = database.begin_write().unwrap();
        rewind_in_write(&write, 114);
        write
            .open_table(schema::PARKED_UNKNOWN)
            .unwrap()
            .insert(key.as_slice(), original.as_slice())
            .unwrap();
        write.commit().unwrap();
        (dir, database)
    }
    type Snapshot = (
        BTreeSet<String>,
        Vec<(String, u64)>,
        Vec<(Vec<u8>, Vec<u8>)>,
    );
    fn snapshot(database: &redb::Database) -> Snapshot {
        let read = database.begin_read().unwrap();
        let names = read
            .list_tables()
            .unwrap()
            .map(|table| table.name().to_owned())
            .collect();
        let metadata = read
            .open_table(schema::META)
            .unwrap()
            .iter()
            .unwrap()
            .map(|row| {
                let (key, value) = row.unwrap();
                (key.value().to_owned(), value.value())
            })
            .collect();
        let original = read
            .open_table(schema::PARKED_UNKNOWN)
            .unwrap()
            .iter()
            .unwrap()
            .map(|row| {
                let (key, value) = row.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect();
        (names, metadata, original)
    }
    fn missing_cleanup(database: &redb::Database) {
        let write = database.begin_write().unwrap();
        assert!(
            write
                .delete_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .unwrap()
        );
        write.commit().unwrap();
    }
    fn assert_cold_open_preserves(dir: &std::path::Path, original: Vec<(Vec<u8>, Vec<u8>)>) {
        let store = crate::Store::open(Some(dir)).unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::PARKED_UNKNOWN).unwrap();
        let held = table
            .iter()
            .unwrap()
            .map(|row| {
                let (key, value) = row.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        assert_eq!(held, original);
        assert!(
            read.open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .unwrap()
                .is_empty()
                .unwrap()
        );
    }

    #[test]
    fn schema_113_upgrade_creates_empty_cleanup_atomically_and_preserves_original_on_fault() {
        let (dir, database) = fixture();
        let write = database.begin_write().unwrap();
        rewind_in_write(&write, 113);
        write.commit().unwrap();
        let before = snapshot(&database);
        assert_eq!(before.0.len(), 200);
        assert_eq!(before.1, vec![(schema::SCHEMA_VERSION_KEY.to_owned(), 113)]);
        fail_next_migration();
        assert!(matches!(
            initialize(&database),
            Err(StoreError::Corrupt("injected migration fault"))
        ));
        assert_eq!(
            snapshot(&database),
            before,
            "failed migration creates neither table nor version and preserves exact source"
        );
        initialize(&database).unwrap();
        let after = snapshot(&database);
        assert_eq!(after.0.len(), 221);
        assert_eq!(
            after.1,
            vec![(
                schema::SCHEMA_VERSION_KEY.to_owned(),
                CURRENT_SCHEMA_VERSION
            )]
        );
        assert_eq!(after.2, before.2);
        assert!(
            database
                .begin_read()
                .unwrap()
                .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .unwrap()
                .is_empty()
                .unwrap()
        );
        drop(database);
        assert_cold_open_preserves(dir.path(), before.2);
    }

    #[test]
    fn already_written_114_missing_only_cleanup_repairs_and_rolls_back_exactly_on_fault() {
        let (dir, database) = fixture();
        missing_cleanup(&database);
        let before = snapshot(&database);
        assert_eq!(before.0.len(), 200);
        assert_eq!(before.1, vec![(schema::SCHEMA_VERSION_KEY.to_owned(), 114)]);
        fail_next_migration();
        assert!(matches!(
            initialize(&database),
            Err(StoreError::Corrupt("injected auxiliary table repair fault"))
        ));
        assert_eq!(snapshot(&database), before);
        initialize(&database).unwrap();
        let after = snapshot(&database);
        assert_eq!(after.0.len(), 221);
        assert_eq!(
            after.1,
            vec![(
                schema::SCHEMA_VERSION_KEY.to_owned(),
                CURRENT_SCHEMA_VERSION
            )]
        );
        assert_eq!(after.2, before.2);
        drop(database);
        assert_cold_open_preserves(dir.path(), before.2);
    }

    #[test]
    fn missing_cleanup_never_relaxes_other_table_or_metadata_mismatches() {
        for case in 0..5 {
            let (_dir, database) = fixture();
            missing_cleanup(&database);
            let write = database.begin_write().unwrap();
            match case {
                0 => {
                    write
                        .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                            "unexpected_schema_table",
                        ))
                        .unwrap();
                }
                1 => {
                    assert!(
                        write
                            .delete_table(schema::MESSAGE_ARCHIVE_REACTIONS)
                            .unwrap()
                    );
                }
                2 => {
                    write
                        .open_table(schema::META)
                        .unwrap()
                        .insert("extra_metadata", 114)
                        .unwrap();
                }
                3 => {
                    write
                        .open_table(schema::META)
                        .unwrap()
                        .remove(schema::SCHEMA_VERSION_KEY)
                        .unwrap();
                }
                4 => {
                    write
                        .open_table(schema::META)
                        .unwrap()
                        .insert(schema::SCHEMA_VERSION_KEY, 999)
                        .unwrap();
                }
                _ => unreachable!(),
            }
            write.commit().unwrap();
            let before = snapshot(&database);
            assert!(
                matches!(initialize(&database), Err(StoreError::TableSetMismatch)),
                "case {case}"
            );
            assert_eq!(
                snapshot(&database),
                before,
                "case {case} must not create any table or alter metadata/source"
            );
        }
    }

    #[test]
    fn missing_cleanup_with_wrong_existing_type_rolls_back_auxiliary_creation() {
        let (_dir, database) = fixture();
        missing_cleanup(&database);
        let write = database.begin_write().unwrap();
        assert!(
            write
                .delete_table(schema::MESSAGE_ARCHIVE_REACTIONS)
                .unwrap()
        );
        write
            .open_table(redb::TableDefinition::<&str, u64>::new(
                "message_archive_reactions",
            ))
            .unwrap()
            .insert("retain_wrong_type_original", 71)
            .unwrap();
        write.commit().unwrap();
        let before = snapshot(&database);
        assert!(matches!(initialize(&database), Err(StoreError::Table(_))));
        assert_eq!(snapshot(&database), before);
        let read = database.begin_read().unwrap();
        assert_eq!(
            read.open_table(redb::TableDefinition::<&str, u64>::new(
                "message_archive_reactions"
            ))
            .unwrap()
            .get("retain_wrong_type_original")
            .unwrap()
            .unwrap()
            .value(),
            71
        );
    }
}
