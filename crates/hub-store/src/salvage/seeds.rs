//! The seed set: every table salvage reads, the categories each feeds, its row decoder and the
//! format versions it reads. A change to one of these row formats after the protocol freeze is a
//! breaking change, not an additive one.
//!
//! A missing table, or one whose key/value types differ, is "not found"; it never fails the job.

use redb::{TableDefinition, TableHandle};

use super::report::SalvageCategory;

/// A seed table's value type. Every seed is bytes today; the read-cursor table keeps a `u64`.
#[derive(Clone, Copy)]
pub enum SeedTableKind {
    Bytes(TableDefinition<'static, &'static [u8], &'static [u8]>),
    U64(TableDefinition<'static, &'static [u8], u64>),
}

impl SeedTableKind {
    /// The name the database holds.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Bytes(table) => table.name().to_owned(),
            Self::U64(table) => table.name().to_owned(),
        }
    }
}

/// How one seed row is decoded and authenticated. The decoder runs per row; a failure drops
/// only that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedDecoder {
    /// Counted only; no typed value is kept.
    Count,
    /// A canonical signed own operation from the account log.
    SourceOperation,
    /// A signed governance operation.
    Governance,
    /// A signed device manifest.
    Manifest,
    /// A relationship document.
    Document,
    /// A relationship document's origin descriptor.
    DocumentOrigin,
    /// An account checkpoint.
    Checkpoint,
    /// A signed relationship event.
    RelationshipEvent,
    /// A peer's signed governance operation.
    PeerGovernance,
    /// A signed hub card.
    HubCard,
    /// A signed block operation.
    Block,
    /// A block interval.
    BlockInterval,
    /// A friend's last known display name.
    ContactName,
    /// An ignore a restored backup carried (BKP-03).
    RestoredIgnore,
    /// A mailbox reply ticket.
    MailboxTicket,
    /// A Space's origin hint.
    RoomOrigin,
    /// One of this user's invite-link keys.
    RoomLinkKey,
    /// A signed backup trust statement.
    BackupTrust,
    /// One entry of the backup friend list.
    BackupFriend,
    /// This account's signed backup floor.
    BackupFloor,
    /// A sealed copy held for a friend.
    HeldCopy,
    /// A held copy's metadata.
    HeldCopyMeta,
    /// A DM archive record.
    DmRecord,
    /// A DM conversation row.
    DmConversation,
    /// A DM reaction row.
    DmReaction,
    /// A DM edit row.
    DmEdit,
    /// A DM tombstone row.
    DmTombstone,
    /// A DM attachment row.
    DmAttachment,
    /// A DM read cursor.
    DmReadCursor,
    /// A physical blob's owner row.
    BlobOwner,
    /// Test only: a decoder that panics, proving one row's panic never ends the scan.
    #[cfg(test)]
    Panic,
}

/// One seed table.
pub struct SeedTable {
    /// The table name in the old store.
    pub name: &'static str,
    pub table: SeedTableKind,
    /// The categories this table feeds. One table may feed two, such as the account log.
    pub categories: &'static [SalvageCategory],
    pub decoder: SeedDecoder,
    /// The most rows this scan reads.
    pub max_rows: u64,
    /// The most value bytes this scan reads.
    pub max_bytes: u64,
}

const SMALL_ROWS: u64 = 65_536;
const SMALL_BYTES: u64 = 256 * 1024 * 1024;
/// Held backup copies: one per trusted owner, each up to the backup file limit, for every friend
/// a full list can trust. A scan counts these bytes; it never holds them.
const HELD_COPY_BYTES: u64 = hub_core::limits::MAX_RELATIONSHIP_PEERS as u64
    * hub_core::account_backup::MAX_ACCOUNT_BACKUP_BYTES as u64;
const ARCHIVE_ROWS: u64 = 4_000_000;
const ARCHIVE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const OWNER_ROWS: u64 = 200_000;
const OWNER_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const PROFILE: &[SalvageCategory] = &[SalvageCategory::Profile];
const FRIENDS: &[SalvageCategory] = &[SalvageCategory::Friends];
const BLOCKS: &[SalvageCategory] = &[SalvageCategory::Blocks];
const SPACES: &[SalvageCategory] = &[SalvageCategory::Spaces];
const DM: &[SalvageCategory] = &[SalvageCategory::DmHistory];
const MAILBOX: &[SalvageCategory] = &[SalvageCategory::Mailbox];
const BUDDIES: &[SalvageCategory] = &[SalvageCategory::BackupBuddies];
const HELD: &[SalvageCategory] = &[SalvageCategory::HeldCopies];
const PROFILE_SPACES: &[SalvageCategory] = &[SalvageCategory::Profile, SalvageCategory::Spaces];
const FRIENDS_PROFILE: &[SalvageCategory] = &[SalvageCategory::Friends, SalvageCategory::Profile];
const SENT_FILES: &[SalvageCategory] = &[SalvageCategory::SentFiles];

macro_rules! bytes_seed {
    ($name:literal, $table:expr, $categories:expr, $decoder:expr, $rows:expr, $bytes:expr) => {
        SeedTable {
            name: $name,
            table: SeedTableKind::Bytes($table),
            categories: $categories,
            decoder: $decoder,
            max_rows: $rows,
            max_bytes: $bytes,
        }
    };
}

/// The seed set, in table-name order.
pub const SEED_TABLES: &[SeedTable] = &[
    bytes_seed!(
        "local_source_log",
        crate::schema::LOCAL_SOURCE_LOG,
        PROFILE_SPACES,
        SeedDecoder::SourceOperation,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "governance",
        crate::schema::GOVERNANCE,
        PROFILE,
        SeedDecoder::Governance,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "manifests",
        crate::schema::MANIFESTS,
        PROFILE,
        SeedDecoder::Manifest,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "documents",
        crate::schema::DOCUMENTS,
        FRIENDS_PROFILE,
        SeedDecoder::Document,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "document_origin_descriptors",
        crate::schema::DOCUMENT_ORIGIN_DESCRIPTORS,
        FRIENDS_PROFILE,
        SeedDecoder::DocumentOrigin,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "checkpoints",
        crate::schema::CHECKPOINTS,
        PROFILE,
        SeedDecoder::Checkpoint,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "relationship_events",
        crate::schema::RELATIONSHIP_EVENTS,
        FRIENDS,
        SeedDecoder::RelationshipEvent,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "peer_governance_evidence",
        crate::schema::PEER_GOVERNANCE_EVIDENCE,
        FRIENDS,
        SeedDecoder::PeerGovernance,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "hub_cards",
        crate::schema::HUB_CARDS,
        FRIENDS,
        SeedDecoder::HubCard,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "hub_card_current",
        crate::schema::HUB_CARD_CURRENT,
        FRIENDS,
        SeedDecoder::HubCard,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "device_routes",
        crate::schema::DEVICE_ROUTES,
        FRIENDS,
        SeedDecoder::Count,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "contact_last_known_names",
        crate::schema::CONTACT_LAST_KNOWN_NAMES,
        FRIENDS,
        SeedDecoder::ContactName,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "restored_ignores",
        crate::schema::RESTORED_IGNORES,
        FRIENDS,
        SeedDecoder::RestoredIgnore,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "account_blocks",
        crate::schema::ACCOUNT_BLOCKS,
        BLOCKS,
        SeedDecoder::Block,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "account_block_intervals",
        crate::schema::ACCOUNT_BLOCK_INTERVALS,
        BLOCKS,
        SeedDecoder::BlockInterval,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "mailbox_tickets",
        crate::mailbox::schema::MAILBOX_TICKETS,
        MAILBOX,
        SeedDecoder::MailboxTicket,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "room_scoped_room_origin",
        crate::schema::ROOM_SCOPED_ROOM_ORIGIN,
        SPACES,
        SeedDecoder::RoomOrigin,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "own_room_link_keys",
        crate::schema::OWN_ROOM_LINK_KEYS,
        SPACES,
        SeedDecoder::RoomLinkKey,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "backup_trust_records",
        crate::schema::BACKUP_TRUST_RECORDS,
        BUDDIES,
        SeedDecoder::BackupTrust,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "account_backup_friends",
        crate::schema::ACCOUNT_BACKUP_FRIENDS,
        BUDDIES,
        SeedDecoder::BackupFriend,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "own_account_backup_versions",
        crate::schema::OWN_ACCOUNT_BACKUP_VERSIONS,
        BUDDIES,
        SeedDecoder::BackupFloor,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "backup_held_copies",
        crate::schema::BACKUP_HELD_COPIES,
        HELD,
        SeedDecoder::HeldCopy,
        SMALL_ROWS,
        HELD_COPY_BYTES
    ),
    bytes_seed!(
        "backup_held_meta",
        crate::schema::BACKUP_HELD_META,
        HELD,
        SeedDecoder::HeldCopyMeta,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "message_archive_records",
        crate::schema::MESSAGE_ARCHIVE_RECORDS,
        DM,
        SeedDecoder::DmRecord,
        ARCHIVE_ROWS,
        ARCHIVE_BYTES
    ),
    bytes_seed!(
        "message_archive_conversations",
        crate::schema::MESSAGE_ARCHIVE_CONVERSATIONS,
        DM,
        SeedDecoder::DmConversation,
        SMALL_ROWS,
        SMALL_BYTES
    ),
    bytes_seed!(
        "message_archive_reactions",
        crate::schema::MESSAGE_ARCHIVE_REACTIONS,
        DM,
        SeedDecoder::DmReaction,
        ARCHIVE_ROWS,
        ARCHIVE_BYTES
    ),
    bytes_seed!(
        "message_archive_edits",
        crate::schema::MESSAGE_ARCHIVE_EDITS,
        DM,
        SeedDecoder::DmEdit,
        ARCHIVE_ROWS,
        ARCHIVE_BYTES
    ),
    bytes_seed!(
        "message_archive_tombstones",
        crate::schema::MESSAGE_ARCHIVE_TOMBSTONES,
        DM,
        SeedDecoder::DmTombstone,
        ARCHIVE_ROWS,
        ARCHIVE_BYTES
    ),
    bytes_seed!(
        "message_archive_attachments",
        crate::schema::MESSAGE_ARCHIVE_ATTACHMENTS,
        DM,
        SeedDecoder::DmAttachment,
        ARCHIVE_ROWS,
        ARCHIVE_BYTES
    ),
    SeedTable {
        name: "message_archive_read_cursors",
        table: SeedTableKind::U64(crate::schema::MESSAGE_ARCHIVE_READ_CURSORS),
        categories: DM,
        decoder: SeedDecoder::DmReadCursor,
        max_rows: SMALL_ROWS,
        max_bytes: SMALL_BYTES,
    },
    bytes_seed!(
        "physical_blob_owners",
        crate::schema::PHYSICAL_BLOB_OWNERS,
        SENT_FILES,
        SeedDecoder::BlobOwner,
        OWNER_ROWS,
        OWNER_BYTES
    ),
];

/// Every shipped schema version salvage reads. The seed decoders are the repository decoders,
/// so this list only grows when the old rows can still be decoded (or when salvage migrates its
/// copy). One stamp covers the whole database, so a table never mixes two readers.
pub const SEED_SCHEMA_VERSIONS: &[u64] = crate::schema_init::SHIPPED_SCHEMA_VERSIONS;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_category_has_at_least_one_seed_or_file_source() {
        let mut covered = BTreeSet::new();
        for seed in SEED_TABLES {
            for category in seed.categories {
                covered.insert(*category);
            }
        }
        for category in SalvageCategory::ALL {
            if matches!(
                category,
                SalvageCategory::Keys
                    | SalvageCategory::Identity
                    | SalvageCategory::Settings
                    | SalvageCategory::SentFiles
            ) {
                continue;
            }
            assert!(
                covered.contains(&category),
                "{category:?} has no seed table"
            );
        }
    }

    #[test]
    fn seed_table_names_are_unique() {
        let mut names = BTreeSet::new();
        for seed in SEED_TABLES {
            assert_eq!(seed.name, seed.table.name().as_str());
            assert!(
                names.insert(seed.name),
                "duplicate seed table {}",
                seed.name
            );
        }
    }
}
