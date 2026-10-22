//! Bounded, redacted device-local transport diagnostics.
//!
//! A record is held in memory when it comes ([`DiagnosticBuffer`]) and
//! written with the others held, in one durable commit, once
//! [`LOCAL_DIAGNOSTIC_FLUSH_RECORDS`] are held or the oldest waited
//! [`LOCAL_DIAGNOSTIC_FLUSH_INTERVAL`] (at its next record or the relayed
//! flusher's next tick, `Store::flush_local_diagnostics_if_due`), before
//! every read of the records, and as the store closes. A blob GET served
//! records one, so one commit each would cost every serve two fsyncs; a crash
//! loses at most the records of the last interval, and nothing else rests on
//! them. The rows, their sequences and their retention are as if each record
//! were written alone.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, StreamSessionId},
    stream_resume::StreamLane,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const ALLOCATOR_BYTES: usize = 2 + 8;
const CHECKSUM_CONTEXT: &str = "hub-store/local-diagnostic-record/v1";
const CHECKSUM_BYTES: usize = 32;
const RECORD_BODY_BYTES: usize = 80;
const RECORD_BYTES: usize = RECORD_BODY_BYTES + CHECKSUM_BYTES;
const KEY_BYTES: usize = AccountId::BYTE_LEN + 8;
const PROVIDER_PREFIX_BYTES: usize = 8;
const PROVIDER_DETAIL_PRESENT: u8 = 1 << 0;
const CONTENT_ID_PREFIX_PRESENT: u8 = 1 << 1;
const ENDPOINT_ID_PREFIX_PRESENT: u8 = 1 << 2;
const AUTHORIZED_PEER_PRESENT: u8 = 1 << 3;
const STREAM_DETAIL_PRESENT: u8 = 1 << 4;
const KNOWN_DETAIL_FLAGS: u8 = PROVIDER_DETAIL_PRESENT
    | CONTENT_ID_PREFIX_PRESENT
    | ENDPOINT_ID_PREFIX_PRESENT
    | AUTHORIZED_PEER_PRESENT
    | STREAM_DETAIL_PRESENT;
pub const MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT: usize = 1_000;
pub const MAX_RECENT_LOCAL_DIAGNOSTICS: usize = 50;
/// How many records a store holds in memory before it writes them (see the
/// module doc).
pub(crate) const LOCAL_DIAGNOSTIC_FLUSH_RECORDS: usize = 50;
/// The longest a record is held in memory before it is written (see the
/// module doc).
pub(crate) const LOCAL_DIAGNOSTIC_FLUSH_INTERVAL: Duration = Duration::from_secs(30);
/// The most records a store holds: while their write fails, one more is
/// refused rather than held, so a sequence is never skipped.
const MAX_PENDING_LOCAL_DIAGNOSTICS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticDirection {
    Inbound,
    Outbound,
    Internal,
}

// Tags 10-12 and 17-19 (`RoomLive`, `RoomSync`, `RoomBootstrap`,
// `RoomSiblingBootstrap`, `RoomTerminalGovernance`, `RoomJoin`) were the
// legacy (non-scoped) room protocols' own diagnostics; those protocols are
// deleted and nothing produces these variants any more, so they are removed
// here -- see `protocol_tag`/`decode_protocol` for why the numeric tags
// themselves stay reserved rather than being reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticProtocol {
    FriendRequest,
    FriendPacket,
    DeviceSync,
    Pairing,
    DeviceCatalog,
    ManifestRefresh,
    PeerGovernance,
    Mailbox,
    Resolver,
    ContentProvider,
    ByteStream,
    LiveAudio,
    AccountRecovery,
    DmHistory,
    ProfilePhoto,
    AccountBackup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticOutcome {
    Connected,
    Accepted,
    Rejected,
    Malformed,
    InvalidSignature,
    TimedOut,
    RateLimited,
    RetryScheduled,
    TransportError,
    Progress,
    Completed,
    Cancelled,
    AuthorityRecoveryRequired,
    AuthorityUnavailable,
    AuthorityConflict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum LocalDiagnosticFriendPacketFailure {
    Carrier = 1,
    ManifestProof = 2,
    SenderAuthority = 3,
    DeviceRoute = 4,
    PacketCrypto = 5,
    Payload = 6,
    DurableIngress = 7,
    LocalAuthority = 8,
    Receipt = 9,
}

impl LocalDiagnosticFriendPacketFailure {
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum LocalDiagnosticRoomSyncFailure {
    ConnectionAuthority = 1,
    ConnectionServiceRejected = 2,
    ConnectionServiceUnavailable = 3,
    ConnectionTransport = 4,
    ConnectionConnect = 5,
    ConnectionStream = 6,
    ConnectionFrame = 7,
    ConnectionProtocol = 8,
    ConnectionIo = 9,
    SessionInvalidBudget = 10,
    SessionInvalidSelection = 11,
    SessionInventoryRevisionChanged = 12,
    SessionInvalidRecoveryInventory = 13,
    SessionInvalidLocalHeads = 14,
    SessionInvalidContentProviderRequest = 15,
    SessionUnexpectedRecord = 16,
    SessionAuthorityRecoveryRequired = 17,
    SessionForwardAuthorityRecoveryRequired = 18,
    SessionLocalIdentityUnavailable = 19,
    SessionInvalidLocalAuthorityEvidence = 20,
    SessionAuthorityRecordLimit = 21,
    SessionInvalidReceivedAuthoritySet = 22,
    SessionCurrentAuthorityTransferChanged = 23,
    SessionInvalidReceivedAuthority = 24,
    SessionAccountAuthorityUnavailable = 25,
    SessionMissingAuthorityRecoveryTarget = 26,
    SessionMultipleAuthorityRecoveryTargets = 27,
    SessionMutualAuthorityRecoveryRequired = 28,
    SessionBudgetExceeded = 29,
    SessionInvalidAutomergeMessage = 30,
    SessionForwardProviderMutation = 31,
    SessionIo = 32,
    SessionScheduledAuthorityChanged = 33,
    SessionScheduledLeaseChanged = 34,
    SessionRoomAuthority = 35,
    SessionInventory = 36,
    SessionRecord = 37,
    SessionAuthorityEvidence = 38,
    SessionAuthorityTransfer = 39,
    SessionAccountAuthority = 40,
    SessionAccountAuthorityStore = 41,
    SessionManifestAuthority = 42,
    SessionEntropy = 43,
    SessionRoomFreeze = 44,
    SessionRoomGenesisFreeze = 45,
    SessionManifestStore = 46,
    SessionStore = 47,
    RepeatedInventoryCursor = 60,
    NonProgressInventoryCursor = 61,
    SessionLimitExceeded = 62,
    AggregateOverflow = 63,
    EqualityUnavailable = 64,
    EqualityRevisionChanged = 65,
    EqualityCatalogChanged = 66,
    EqualityHeadsChanged = 67,
    EqualitySnapshot = 68,
    EqualityAuthority = 69,
    SessionIoAuthority = 70,
    SessionIoNetworkTerminal = 71,
    SessionIoNetworkInvalidSession = 72,
    SessionIoNetworkWrongRoom = 73,
    SessionIoNetworkUnexpectedFlow = 74,
    SessionIoNetworkDuplicateOffer = 75,
    SessionIoNetworkInventoryOrder = 76,
    SessionIoNetworkInventoryExhausted = 77,
    SessionIoNetworkInvalidDocument = 78,
    SessionIoNetworkDocumentNotOffered = 79,
    SessionIoNetworkRecoveryPlanMismatch = 80,
    SessionIoNetworkDocumentNotSelected = 81,
    SessionIoNetworkBudgetExceeded = 82,
    SessionIoNetworkRecordLimit = 83,
    SessionIoNetworkNotConverged = 84,
    SessionIoNetworkSequenceExhausted = 85,
    SessionIoNetworkUnexpectedSequence = 86,
    SessionIoNetworkRecord = 87,
    SessionIoNetworkFrame = 88,
    SessionIoNetworkStream = 89,
    SessionIoNetworkAuthorityTransfer = 90,
    SessionIoNetworkResource = 91,
    SessionIoInventory = 92,
    SessionIoAdmission = 93,
    SessionIoContentProvider = 94,
    SessionIoMemberProfile = 95,
    SessionIoRoomFreeze = 96,
    SessionIoRecord = 97,
    SessionIoUnexpectedRecoveryRecord = 98,
    SessionIoInvalidMemberProfile = 99,
    SessionIoMemberProfileLocalIdentityMismatch = 100,
    SessionIoMemberProfileAccessDenied = 101,
    SessionIoMemberProfileAccountNotMember = 102,
    SessionIoMemberProfileAuthorityUnavailable = 103,
    SessionIoMemberProfileLocalProfileUnavailable = 104,
    SessionIoMemberProfileInvalid = 105,
    SessionIoMemberProfileProjectionChanged = 106,
    SessionIoMemberProfileAuthority = 107,
    SessionIoMemberProfileManifestAuthority = 108,
    SessionIoMemberProfileRoomAccountAuthority = 109,
    SessionIoMemberProfileAccountView = 110,
    SessionIoMemberProfileCache = 111,
    SessionIoNetworkTerminalScopeViolation = 112,
    ConnectionSigning = 113,
    SessionNetwork = 114,
    ConnectionPeerStaleAccountAuthority = 115,
    ConnectionPeerStaleRoomAuthority = 116,
    SiblingPrepareAuthority = 120,
    SiblingEstablishAuthority = 121,
    SiblingEstablishConnect = 122,
    SiblingEstablishStream = 123,
    SiblingEstablishFrame = 124,
    SiblingEstablishService = 125,
    SiblingEstablishProtocol = 126,
    SiblingEstablishIo = 127,
    SiblingEstablishUnavailable = 128,
    SiblingAttemptTimedOut = 129,
    SiblingReceiverInvalidBudget = 130,
    SiblingReceiverInvalidPlan = 131,
    SiblingReceiverUnexpectedRecord = 132,
    SiblingReceiverInvalidClosure = 133,
    SiblingReceiverAuthorityRecordLimit = 134,
    SiblingReceiverAuthorityTransfer = 135,
    SiblingReceiverHeadMismatch = 136,
    SiblingReceiverInstalledMismatch = 137,
    SiblingReceiverChangeBudgetExceeded = 138,
    SiblingReceiverInvalidAutomergeMessage = 139,
    SiblingReceiverIoAuthority = 140,
    SiblingReceiverIoProtocol = 141,
    SiblingReceiverAuthorization = 142,
    SiblingReceiverRecord = 143,
    SiblingReceiverShape = 144,
    SiblingReceiverCanonical = 145,
    SiblingReceiverLimit = 146,
    SiblingReceiverDocument = 147,
    SiblingReceiverAdmission = 148,
    SiblingReceiverRegistry = 149,
    SiblingReceiverNetwork = 150,
    SiblingEstablishServiceAuthorityPages = 151,
    SiblingEstablishServiceVerifyProvider = 152,
    SiblingEstablishServiceAuthorizeProvider = 153,
    SiblingEstablishServiceRevalidate = 154,
    SiblingEstablishServiceSignReceiver = 155,
    SessionDocumentMissingDependencies = 156,
    SessionDocumentRemoteHeadsMismatch = 157,
    SessionDocumentConcurrentChange = 158,
    SessionDocumentScope = 159,
    SessionDocumentMalformed = 160,
    SessionDocumentAuthority = 161,
    SessionDocumentBudget = 162,
    SessionDocumentStore = 163,
    SessionDocumentEngine = 164,
    SiblingProviderCurrentAuthorityChanged = 165,
    SiblingProviderPeerAuthorityInvalid = 166,
    SiblingProviderManifest = 167,
    SiblingProviderRoomAuthority = 168,
    SiblingProviderRoomReference = 169,
    SiblingProviderShape = 170,
    SiblingProviderCrypto = 171,
    SiblingProviderEntropy = 172,
    SiblingProviderClock = 173,
    SiblingProviderNonce = 174,
    SiblingProviderRecoveryPlan = 175,
    SiblingProviderPreparedStateChanged = 176,
    SiblingProviderIntentUnavailable = 177,
    SiblingProviderAccountViewUnavailable = 178,
    SiblingProviderInvalidAccountView = 179,
    SiblingProviderInvalidPrepared = 180,
    SiblingProviderStore = 181,
    SiblingFrameReceiverHelloWrite = 182,
    SiblingFrameReceiverAuthorityPagesWrite = 183,
    SiblingFrameProviderHelloRead = 184,
    SiblingFrameProviderAuthorityPagesRead = 185,
    SiblingFrameProviderProofRead = 186,
    SiblingFrameReceiverProofWrite = 187,
    SiblingFrameReadyRead = 188,
    SiblingReadyReadTimeout = 189,
    SiblingReadyReadHeader = 190,
    SiblingReadyReadBody = 191,
    SiblingReadyReadUnexpectedMessageType = 192,
    SiblingReadyReadResource = 193,
    SiblingReadyReadMalformedFrame = 194,
    SiblingReadyReadCanonical = 195,
    SiblingReadyReadUnexpectedWrite = 196,
    SiblingProviderDriver = 197,
    SiblingDriverInvalidBudget = 198,
    SiblingDriverLocalIdentityUnavailable = 199,
    SiblingDriverSnapshotChanged = 200,
    SiblingDriverDocumentLimit = 201,
    SiblingDriverAuthorityRecordLimit = 202,
    SiblingDriverMissingProviderMessage = 203,
    SiblingDriverUnexpectedRecord = 204,
    SiblingDriverHeadMismatch = 205,
    SiblingDriverInstalledMismatch = 206,
    SiblingDriverChangeBudgetExceeded = 207,
    SiblingDriverInvalidAutomergeMessage = 208,
    SiblingDriverInvalidRetention = 209,
    SiblingDriverInvalidMetadataReceipt = 210,
    SiblingDriverBootstrap = 211,
    SiblingDriverAuthorization = 212,
    SiblingDriverIo = 213,
    SiblingDriverCanonical = 214,
    SiblingDriverRecord = 215,
    SiblingDriverShape = 216,
    SiblingDriverLimit = 217,
    SiblingDriverDocument = 218,
    SiblingDriverAuthorityTransfer = 219,
    SiblingDriverStore = 220,
    SessionDocumentSessionSnapshotChanged = 221,
    SessionDocumentRegistryRevisionChanged = 222,
    SessionDocumentCommitRevisionConflict = 223,
    SessionDocumentPeerStateConflict = 224,
    SessionDocumentSegmentAlreadyAccepted = 225,
    SessionDocumentNoNewOperations = 226,
    SessionDocumentPendingRetentionConflict = 227,
    SiblingDriverIoAuthority = 228,
    SiblingDriverIoTerminal = 229,
    SiblingDriverIoInvalidSession = 230,
    SiblingDriverIoInstalledBindingMismatch = 231,
    SiblingDriverIoNotComplete = 232,
    SiblingDriverIoSequenceExhausted = 233,
    SiblingDriverIoRecord = 234,
    SiblingDriverIoFlow = 235,
    SiblingDriverIoFrame = 236,
    SiblingDriverIoStream = 237,
    SiblingDriverIoResource = 238,
    SiblingDriverFlowSessionState = 239,
    SiblingDriverFlowScope = 240,
    SiblingDriverFlowInventory = 241,
    SiblingDriverFlowMetadataOrder = 242,
    SiblingDriverFlowRetentionOrder = 243,
    SiblingDriverFlowUnexpected = 244,
    SiblingDriverFlowLimit = 245,
    SiblingDriverFlowSequence = 246,
    SiblingDriverFlowRecord = 247,
    SiblingDriverFlowFrame = 248,
    SiblingDriverFlowStream = 249,
    SiblingDriverFlowAuthorityTransfer = 250,
    SiblingDriverFlowResource = 251,
    ConnectionConnectResource = 252,
    ConnectionConnectTimeout = 253,
    ConnectionConnectIrohSetup = 254,
    ConnectionConnectIrohConnecting = 255,
    ConnectionConnectIrohConnection = 256,
    ConnectionConnectIrohOther = 257,
    ConnectionFrameReadTimeout = 258,
    ConnectionFrameWriteTimeout = 259,
    ConnectionFrameHeaderEarly = 260,
    ConnectionFrameHeaderTransport = 261,
    ConnectionFrameBodyEarly = 262,
    ConnectionFrameBodyTransport = 263,
    ConnectionFrameWriteStopped = 264,
    ConnectionFrameWriteConnectionLost = 265,
    ConnectionFrameUnexpectedMessageType = 266,
    ConnectionFrameResource = 267,
    ConnectionFrameShape = 268,
    ConnectionFrameCanonical = 269,
    ConnectionConnectSetupSelfConnect = 270,
    ConnectionConnectSetupNoAddress = 271,
    ConnectionConnectSetupNoq = 272,
    ConnectionConnectSetupInternal = 273,
    ConnectionConnectSetupLocallyRejected = 274,
    ConnectionConnectSetupEndpointClosed = 275,
    ConnectionConnectSetupInvalidAlpn = 276,
    ConnectionConnectSetupOther = 277,
    ConnectionFrameHeaderReset = 278,
    ConnectionFrameHeaderConnectionLost = 279,
    ProviderNoPath = 280,
    AuthorityCrossAccountNoPath = 281,
    AuthoritySameAccountNoPath = 282,
    ProviderRouteUnavailable = 283,
    ProviderRouteDeviceRevalidation = 284,
    ProviderRouteInvalidAuthorityBinding = 285,
    ProviderRouteExpired = 286,
    ProviderRouteConflicted = 287,
    ProviderRouteRevalidation = 288,
    IncompletePostCommitAuthority = 289,
    IncompleteCloseWrite = 290,
    IncompleteRemoteClose = 291,
    IncompleteCleanEof = 292,
    SessionRetryWithoutClose = 293,
    SessionRoomAuthorityUnavailable = 294,
    SessionRoomAuthorityStateUnavailable = 295,
    SessionRoomAuthorityDocumentUnavailable = 296,
    SessionRoomAuthorityDurableMismatch = 297,
    SessionRoomAuthorityStaleAccount = 298,
    SessionRoomAuthorityRevisionChanged = 299,
    SessionRoomAuthorityCommitGuard = 300,
    SessionRoomAuthorityBindingLimit = 301,
    SessionRoomAuthorityInvalidLocalCommit = 302,
    SessionRoomAuthorityForwardTarget = 303,
    SessionRoomAuthorityRecoveryOverlay = 304,
    SessionRoomAuthorityBranding = 305,
    SessionRoomAuthorityPostDurable = 306,
    SessionRoomAuthorityCoreStore = 307,
    SessionRoomAuthorityDocumentStore = 308,
    SessionRoomAuthorityJoinedClosureStore = 309,
    SessionRoomAuthorityGovernanceStore = 310,
    SessionRoomAuthorityExistingRecoveryStore = 311,
    SessionRoomAuthorityPeerSyncStore = 312,
    SessionRoomAuthorityStore = 313,
    SessionRoomAuthorityEntropy = 314,
    SessionRoomAuthorityPhysicalBlobPermit = 315,
    SessionRoomAuthorityAlreadyInstalled = 316,
    SessionExistingRecoveryInvalidInput = 317,
    SessionExistingRecoveryMissingRoomCore = 318,
    SessionExistingRecoveryRevisionExhausted = 319,
    SessionExistingRecoveryRoomRevisionConflict = 320,
    SessionExistingRecoveryDocumentCasChanged = 321,
    SessionExistingRecoveryFinalCatalogMismatch = 322,
    SessionExistingRecoveryAuthorityBindingMismatch = 323,
    SessionExistingRecoveryAdmittedTargetMismatch = 324,
    SessionExistingRecoveryStrictFreezeOpeningRequired = 325,
    SessionExistingRecoveryDependencyMismatch = 326,
    SessionExistingRecoveryStableReceiptMismatch = 327,
    SessionExistingRecoveryCommitIndeterminate = 328,
    SessionExistingRecoveryDocumentStore = 329,
    SessionExistingRecoveryAuthorityStore = 330,
    SessionExistingRecoveryRetentionStore = 331,
    SessionExistingRecoveryAttachmentStore = 332,
    SessionExistingRecoverySealedBundleDependencyMismatch = 333,
    SessionExistingRecoverySelectedCheckpointMalformed = 334,
    SessionExistingRecoverySelectedCheckpointMissing = 335,
    SessionExistingRecoverySelectedCheckpointHashMismatch = 336,
    SessionExistingRecoveryMissingChannelIndexDependency = 337,
    SessionExistingRecoverySegmentPlacementMismatch = 338,
    SessionExistingRecoverySegmentBaseLaneMismatch = 339,
    SessionExistingRecoverySelectedSegmentDependencyMissing = 340,
    SessionExistingRecoveryStableReceiptMissing = 341,
}

impl LocalDiagnosticRoomSyncFailure {
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticStreamTransportPath {
    Unknown,
    Direct,
    Relay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticStreamDetail {
    pub session_id: StreamSessionId,
    pub lane: Option<StreamLane>,
    pub transport_path: LocalDiagnosticStreamTransportPath,
    pub endpoint_id_prefix: [u8; 8],
    pub authorized_peer_account_id: AccountId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticProviderDetail {
    pub content_id_prefix: Option<[u8; 8]>,
    pub ciphertext_hash_prefix: [u8; 8],
    pub endpoint_id_prefix: Option<[u8; 8]>,
    /// Exact peer identity supplied only after app-layer authorization.
    pub authorized_peer_account_id: Option<AccountId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticObservation {
    pub direction: LocalDiagnosticDirection,
    pub protocol: LocalDiagnosticProtocol,
    pub outcome: LocalDiagnosticOutcome,
    pub room_sync_failure: Option<LocalDiagnosticRoomSyncFailure>,
    pub byte_count: u64,
    pub provider_detail: Option<LocalDiagnosticProviderDetail>,
    pub stream_detail: Option<LocalDiagnosticStreamDetail>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDiagnosticRecord {
    pub sequence: u64,
    pub occurred_at_ms: u64,
    pub observation: LocalDiagnosticObservation,
    pub friend_packet_failure: Option<LocalDiagnosticFriendPacketFailure>,
}

/// The records a store holds in memory until it writes them (see the module
/// doc). Its lock is taken before their write transaction begins and held
/// until it ended, so records are written in their sequence order, one write
/// at a time.
#[derive(Default)]
pub(crate) struct DiagnosticBuffer {
    pending: Mutex<PendingDiagnostics>,
}

impl DiagnosticBuffer {
    pub(crate) fn lock(&self) -> MutexGuard<'_, PendingDiagnostics> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a [`DiagnosticBuffer`] holds: records in the order they came, each
/// with its account.
#[derive(Default)]
pub(crate) struct PendingDiagnostics {
    records: Vec<(AccountId, LocalDiagnosticRecord)>,
    /// When the oldest record held came.
    since: Option<Instant>,
}

impl PendingDiagnostics {
    /// Whether the records held are due to be written (see the module doc).
    fn due(&self) -> bool {
        self.records.len() >= LOCAL_DIAGNOSTIC_FLUSH_RECORDS
            || self
                .since
                .is_some_and(|since| since.elapsed() >= LOCAL_DIAGNOSTIC_FLUSH_INTERVAL)
    }

    /// Forgets every record held, as the table's repair empties it.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Store {
    /// Writes the local diagnostics held in memory if they are due (see the
    /// `local_diagnostics` module doc): the relayed flusher asks at every
    /// tick, so none waits much past the interval. Cheap while none is due.
    pub fn flush_local_diagnostics_if_due(&self) -> Result<(), LocalDiagnosticStoreError> {
        let mut pending = self.local_diagnostic_buffer.lock();
        if pending.due() {
            write_pending(self, &mut pending)?;
        }
        Ok(())
    }

    /// Whether local diagnostics held in memory are due to be written
    /// ([`Self::flush_local_diagnostics_if_due`]).
    pub fn local_diagnostics_due(&self) -> bool {
        self.local_diagnostic_buffer.lock().due()
    }

    /// Writes every local diagnostic held in memory, in one durable commit.
    pub fn flush_local_diagnostics(&self) -> Result<(), LocalDiagnosticStoreError> {
        write_pending(self, &mut self.local_diagnostic_buffer.lock())
    }
}

/// Writes every record `pending` holds in one durable commit, as each one's
/// own append would have, then forgets them. A store failure keeps them for
/// the next try; a table that disagrees with them -- its repair emptied it
/// meanwhile -- drops them, diagnostics only.
fn write_pending(
    store: &Store,
    pending: &mut PendingDiagnostics,
) -> Result<(), LocalDiagnosticStoreError> {
    if pending.records.is_empty() {
        return Ok(());
    }
    match write_records(store, &pending.records) {
        Ok(()) => {
            pending.clear();
            Ok(())
        }
        Err(error @ LocalDiagnosticStoreError::Corrupt(_)) => {
            pending.clear();
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn write_records(
    store: &Store,
    records: &[(AccountId, LocalDiagnosticRecord)],
) -> Result<(), LocalDiagnosticStoreError> {
    let write = store.begin_durable_write()?;
    {
        let mut allocators = write.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
        let mut diagnostics = write.open_table(schema::LOCAL_DIAGNOSTICS)?;
        let mut allocated = BTreeMap::<AccountId, u64>::new();
        for (account_id, record) in records {
            let previous_sequence = record.sequence - 1;
            if !allocated.contains_key(account_id) {
                let stored = allocators
                    .get(account_id.as_bytes().as_slice())?
                    .map(|value| decode_allocator(value.value()))
                    .transpose()?
                    .unwrap_or(0);
                if stored != previous_sequence {
                    return Err(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic allocator does not precede the records held",
                    ));
                }
                if previous_sequence > 0 {
                    let latest_key = diagnostic_key(*account_id, previous_sequence);
                    let newest = diagnostics
                        .get(latest_key.as_slice())?
                        .map(|value| value.value().to_vec())
                        .ok_or(LocalDiagnosticStoreError::Corrupt(
                            "diagnostic allocator has no latest record",
                        ))?;
                    decode_record(*account_id, latest_key.as_slice(), &newest)?;
                }
            }
            allocated.insert(*account_id, record.sequence);
            if previous_sequence >= MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 {
                let oldest_sequence =
                    previous_sequence - MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 + 1;
                let oldest_key = diagnostic_key(*account_id, oldest_sequence);
                if diagnostics.remove(oldest_key.as_slice())?.is_none() {
                    return Err(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic retained suffix is incomplete",
                    ));
                }
            }
            let key = diagnostic_key(*account_id, record.sequence);
            if diagnostics.get(key.as_slice())?.is_some() {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic allocator reused a sequence",
                ));
            }
            let encoded = encode_record(
                record.occurred_at_ms,
                record.observation,
                record.friend_packet_failure,
            );
            diagnostics.insert(key.as_slice(), encoded.as_slice())?;
        }
        for (account_id, sequence) in allocated {
            let encoded = encode_allocator(sequence);
            allocators.insert(account_id.as_bytes().as_slice(), encoded.as_slice())?;
        }
    }
    store.commit_durable(write)?;
    Ok(())
}

pub struct LocalDiagnosticRepository<'store> {
    store: &'store Store,
}

impl<'store> LocalDiagnosticRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn append(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
        self.append_with_scoped_failure(account_id, occurred_at_ms, observation, None)
    }

    pub fn append_friend_packet_rejection(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
        failure: LocalDiagnosticFriendPacketFailure,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
        self.append_with_scoped_failure(account_id, occurred_at_ms, observation, Some(failure))
    }

    fn append_with_scoped_failure(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
        friend_packet_failure: Option<LocalDiagnosticFriendPacketFailure>,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
        validate_record(observation, friend_packet_failure)?;
        let mut pending = self.store.local_diagnostic_buffer.lock();
        if pending.records.len() >= MAX_PENDING_LOCAL_DIAGNOSTICS {
            write_pending(self.store, &mut pending)?;
        }
        let held = pending
            .records
            .iter()
            .rev()
            .find(|(held, _)| *held == account_id)
            .map(|(_, record)| record.sequence);
        let previous_sequence = match held {
            Some(sequence) => sequence,
            None => {
                let read = self.store.database().begin_read()?;
                let allocators = read.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
                let stored = allocators
                    .get(account_id.as_bytes().as_slice())?
                    .map(|value| decode_allocator(value.value()))
                    .transpose()?;
                stored.unwrap_or(0)
            }
        };
        let sequence = previous_sequence
            .checked_add(1)
            .ok_or(LocalDiagnosticStoreError::SequenceExhausted)?;
        let record = LocalDiagnosticRecord {
            sequence,
            occurred_at_ms,
            observation,
            friend_packet_failure,
        };
        pending.records.push((account_id, record));
        pending.since.get_or_insert_with(Instant::now);
        if pending.due()
            && let Err(error) = write_pending(self.store, &mut pending)
        {
            // Held for the next write; the record itself is taken.
            tracing::warn!(%error, "local diagnostics: writing the records held failed");
        }
        Ok(record)
    }

    pub fn recent(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticStoreError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticStoreError::InvalidLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.store.flush_local_diagnostics()?;
        let read = self.store.database().begin_read()?;
        let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        for entry in diagnostics.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            records.push(decode_record(account_id, key.value(), value.value())?);
            if records.len() > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
        }
        records.reverse();
        records.truncate(limit);
        Ok(records)
    }

    pub fn recent_for_protocol(
        &self,
        account_id: AccountId,
        protocol: LocalDiagnosticProtocol,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticStoreError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticStoreError::InvalidLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.store.flush_local_diagnostics()?;
        let read = self.store.database().begin_read()?;
        let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        let mut scanned = 0_usize;
        for entry in diagnostics.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            scanned = scanned
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ))?;
            if scanned > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
            let record = decode_record(account_id, key.value(), value.value())?;
            if record.observation.protocol == protocol {
                records.push(record);
            }
        }
        records.reverse();
        records.truncate(limit);
        Ok(records)
    }

    pub fn recent_friend_packet_rejections(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticStoreError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticStoreError::InvalidLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.store.flush_local_diagnostics()?;
        let read = self.store.database().begin_read()?;
        let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        let mut scanned = 0_usize;
        for entry in diagnostics.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            scanned = scanned
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ))?;
            if scanned > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
            let record = decode_record(account_id, key.value(), value.value())?;
            if record.observation.protocol == LocalDiagnosticProtocol::FriendPacket
                && record.observation.direction == LocalDiagnosticDirection::Inbound
                && record.observation.outcome == LocalDiagnosticOutcome::Rejected
                && record.friend_packet_failure.is_some()
            {
                records.push(record);
            }
        }
        records.reverse();
        records.truncate(limit);
        Ok(records)
    }

    pub fn retained_count(
        &self,
        account_id: AccountId,
    ) -> Result<usize, LocalDiagnosticStoreError> {
        self.store.flush_local_diagnostics()?;
        let read = self.store.database().begin_read()?;
        let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS)?;
        let (start, end) = account_range(account_id);
        let mut count = 0_usize;
        for entry in diagnostics.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            decode_record(account_id, key.value(), value.value())?;
            count = count
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count overflow",
                ))?;
            if count > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic count exceeds retention limit",
                ));
            }
        }
        Ok(count)
    }
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), LocalDiagnosticStoreError> {
    let read = database.begin_read()?;
    let allocators = read.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
    let mut allocated = BTreeMap::new();
    for entry in allocators.iter()? {
        let (key, value) = entry?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator key is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(key.value().try_into().expect("account id"));
        allocated.insert(account_id, decode_allocator(value.value())?);
    }

    let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS)?;
    #[derive(Clone, Copy, Default)]
    struct Suffix {
        first: u64,
        last: u64,
        count: usize,
    }

    let mut suffixes = BTreeMap::<AccountId, Suffix>::new();
    for entry in diagnostics.iter()? {
        let (key, value) = entry?;
        let (account_id, sequence) = decode_key(key.value())?;
        let record = decode_record(account_id, key.value(), value.value())?;
        if record.sequence != sequence
            || allocated
                .get(&account_id)
                .is_none_or(|latest| sequence > *latest)
        {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator binding is invalid",
            ));
        }
        let suffix = suffixes.entry(account_id).or_default();
        if suffix.count == 0 {
            suffix.first = sequence;
        } else if suffix.last.checked_add(1) != Some(sequence) {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic retained suffix has a gap",
            ));
        }
        suffix.last = sequence;
        suffix.count = suffix
            .count
            .checked_add(1)
            .ok_or(LocalDiagnosticStoreError::Corrupt(
                "diagnostic count overflow",
            ))?;
        if suffix.count > MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic count exceeds retention limit",
            ));
        }
    }
    if suffixes.len() != allocated.len() {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator has no retained suffix",
        ));
    }
    for (account_id, latest) in allocated {
        let suffix = suffixes
            .get(&account_id)
            .ok_or(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator has no retained suffix",
            ))?;
        let expected_count =
            usize::try_from(latest.min(MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64))
                .expect("bounded diagnostic count");
        let expected_first = latest - expected_count as u64 + 1;
        if suffix.first != expected_first || suffix.last != latest || suffix.count != expected_count
        {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic retained suffix does not match allocator",
            ));
        }
    }
    Ok(())
}

fn diagnostic_key(account_id: AccountId, sequence: u64) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(&sequence.to_be_bytes());
    key
}

fn account_range(account_id: AccountId) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    (
        diagnostic_key(account_id, 0),
        diagnostic_key(account_id, u64::MAX),
    )
}

fn decode_key(key: &[u8]) -> Result<(AccountId, u64), LocalDiagnosticStoreError> {
    if key.len() != KEY_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic key length is invalid",
        ));
    }
    let account_id = AccountId::from_bytes(
        key[..AccountId::BYTE_LEN]
            .try_into()
            .expect("diagnostic account id"),
    );
    let sequence = u64::from_be_bytes(
        key[AccountId::BYTE_LEN..]
            .try_into()
            .expect("diagnostic sequence"),
    );
    if sequence == 0 {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic sequence is zero",
        ));
    }
    Ok((account_id, sequence))
}

fn encode_allocator(sequence: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut encoded = [0_u8; ALLOCATOR_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..].copy_from_slice(&sequence.to_be_bytes());
    encoded
}

fn decode_allocator(encoded: &[u8]) -> Result<u64, LocalDiagnosticStoreError> {
    if encoded.len() != ALLOCATOR_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator length is invalid",
        ));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("allocator version"));
    let sequence = u64::from_be_bytes(encoded[2..].try_into().expect("allocator sequence"));
    if version != VALUE_VERSION || sequence == 0 {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic allocator value is invalid",
        ));
    }
    Ok(sequence)
}

fn encode_record(
    occurred_at_ms: u64,
    observation: LocalDiagnosticObservation,
    friend_packet_failure: Option<LocalDiagnosticFriendPacketFailure>,
) -> [u8; RECORD_BYTES] {
    let mut encoded = [0_u8; RECORD_BYTES];
    encoded[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&occurred_at_ms.to_be_bytes());
    encoded[10] = direction_tag(observation.direction);
    encoded[11] = protocol_tag(observation.protocol);
    encoded[12] = outcome_tag(observation.outcome);
    let scoped_failure_code = observation.room_sync_failure.map_or_else(
        || friend_packet_failure.map_or(0, |failure| failure as u16),
        |failure| failure as u16,
    );
    encoded[14..16].copy_from_slice(&scoped_failure_code.to_be_bytes());
    encoded[16..24].copy_from_slice(&observation.byte_count.to_be_bytes());
    if let Some(detail) = observation.provider_detail {
        encoded[13] |= PROVIDER_DETAIL_PRESENT;
        if let Some(prefix) = detail.content_id_prefix {
            encoded[13] |= CONTENT_ID_PREFIX_PRESENT;
            encoded[24..32].copy_from_slice(&prefix);
        }
        encoded[32..40].copy_from_slice(&detail.ciphertext_hash_prefix);
        if let Some(prefix) = detail.endpoint_id_prefix {
            encoded[13] |= ENDPOINT_ID_PREFIX_PRESENT;
            encoded[40..48].copy_from_slice(&prefix);
        }
        if let Some(account_id) = detail.authorized_peer_account_id {
            encoded[13] |= AUTHORIZED_PEER_PRESENT;
            encoded[48..80].copy_from_slice(account_id.as_bytes());
        }
    }
    if let Some(detail) = observation.stream_detail {
        encoded[13] |= STREAM_DETAIL_PRESENT;
        encoded[14] = detail.lane.map_or(0, StreamLane::code);
        encoded[15] = stream_transport_path_tag(detail.transport_path);
        encoded[24..40].copy_from_slice(detail.session_id.as_bytes());
        encoded[40..48].copy_from_slice(&detail.endpoint_id_prefix);
        encoded[48..80].copy_from_slice(detail.authorized_peer_account_id.as_bytes());
    }
    let checksum = blake3::derive_key(CHECKSUM_CONTEXT, &encoded[..RECORD_BODY_BYTES]);
    encoded[RECORD_BODY_BYTES..].copy_from_slice(&checksum);
    encoded
}

fn decode_record(
    expected_account: AccountId,
    key: &[u8],
    encoded: &[u8],
) -> Result<LocalDiagnosticRecord, LocalDiagnosticStoreError> {
    let (account_id, sequence) = decode_key(key)?;
    if account_id != expected_account || encoded.len() != RECORD_BYTES {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic record binding is invalid",
        ));
    }
    let (body, checksum) = encoded.split_at(RECORD_BODY_BYTES);
    if blake3::derive_key(CHECKSUM_CONTEXT, body).as_slice() != checksum {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic record checksum is invalid",
        ));
    }
    let version = u16::from_be_bytes(body[..2].try_into().expect("diagnostic version"));
    if version != VALUE_VERSION {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic value version is unsupported",
        ));
    }
    let protocol = decode_protocol(body[11])?;
    let flags = body[13];
    if flags & !KNOWN_DETAIL_FLAGS != 0 {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic detail flags are invalid",
        ));
    }
    let (provider_detail, stream_detail) = decode_details(protocol, flags, body)?;
    let scoped_failure = body[14..16].try_into().expect("protocol-scoped failure");
    let friend_packet_failure = decode_friend_packet_failure(protocol, scoped_failure)?;
    let observation = LocalDiagnosticObservation {
        direction: decode_direction(body[10])?,
        protocol,
        outcome: decode_outcome(body[12])?,
        // The legacy (non-scoped) room protocols this once decoded a
        // failure detail for are deleted; no protocol can carry one any
        // more (`validate_observation`), so this is always `None`.
        room_sync_failure: None,
        byte_count: u64::from_be_bytes(body[16..24].try_into().expect("diagnostic byte count")),
        provider_detail,
        stream_detail,
    };
    validate_record(observation, friend_packet_failure)
        .map_err(|_| LocalDiagnosticStoreError::Corrupt("diagnostic provider detail is invalid"))?;
    Ok(LocalDiagnosticRecord {
        sequence,
        occurred_at_ms: u64::from_be_bytes(body[2..10].try_into().expect("diagnostic timestamp")),
        observation,
        friend_packet_failure,
    })
}

fn decode_details(
    protocol: LocalDiagnosticProtocol,
    flags: u8,
    body: &[u8],
) -> Result<
    (
        Option<LocalDiagnosticProviderDetail>,
        Option<LocalDiagnosticStreamDetail>,
    ),
    LocalDiagnosticStoreError,
> {
    if protocol == LocalDiagnosticProtocol::ByteStream && flags == STREAM_DETAIL_PRESENT {
        let lane = match body[14] {
            0 => None,
            code => Some(
                StreamLane::from_code(code)
                    .map_err(|_| LocalDiagnosticStoreError::Corrupt("stream lane is invalid"))?,
            ),
        };
        let session_id =
            StreamSessionId::from_bytes(body[24..40].try_into().expect("stream session id"));
        if session_id.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "stream session id is invalid",
            ));
        }
        return Ok((
            None,
            Some(LocalDiagnosticStreamDetail {
                session_id,
                lane,
                transport_path: decode_stream_transport_path(body[15])?,
                endpoint_id_prefix: body[40..48].try_into().expect("endpoint id prefix"),
                authorized_peer_account_id: AccountId::from_bytes(
                    body[48..80].try_into().expect("authorized peer account id"),
                ),
            }),
        ));
    }
    let detail_present = flags & PROVIDER_DETAIL_PRESENT != 0;
    let content_present = flags & CONTENT_ID_PREFIX_PRESENT != 0;
    let endpoint_present = flags & ENDPOINT_ID_PREFIX_PRESENT != 0;
    let peer_present = flags & AUTHORIZED_PEER_PRESENT != 0;
    if flags & STREAM_DETAIL_PRESENT != 0
        || !detail_present && (content_present || endpoint_present || peer_present)
    {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic provider flags are inconsistent",
        ));
    }
    if protocol != LocalDiagnosticProtocol::FriendPacket && body[14..16] != [0; 2]
        || !content_present && body[24..32] != [0; PROVIDER_PREFIX_BYTES]
        || !detail_present && body[32..40] != [0; PROVIDER_PREFIX_BYTES]
        || !endpoint_present && body[40..48] != [0; PROVIDER_PREFIX_BYTES]
        || !peer_present && body[48..80] != [0; AccountId::BYTE_LEN]
    {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic absent provider field is nonzero",
        ));
    }
    if protocol != LocalDiagnosticProtocol::ContentProvider && detail_present
        || protocol == LocalDiagnosticProtocol::ContentProvider && !detail_present
    {
        return Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic protocol and provider detail disagree",
        ));
    }
    if !detail_present {
        return Ok((None, None));
    }
    Ok((
        Some(LocalDiagnosticProviderDetail {
            content_id_prefix: content_present
                .then(|| body[24..32].try_into().expect("content id prefix")),
            ciphertext_hash_prefix: body[32..40].try_into().expect("ciphertext hash prefix"),
            endpoint_id_prefix: endpoint_present
                .then(|| body[40..48].try_into().expect("endpoint id prefix")),
            authorized_peer_account_id: peer_present.then(|| {
                AccountId::from_bytes(body[48..80].try_into().expect("authorized peer account id"))
            }),
        }),
        None,
    ))
}

fn validate_observation(
    observation: LocalDiagnosticObservation,
) -> Result<(), LocalDiagnosticStoreError> {
    if (observation.protocol == LocalDiagnosticProtocol::ContentProvider)
        != observation.provider_detail.is_some()
        || observation.stream_detail.is_some()
            && observation.protocol != LocalDiagnosticProtocol::ByteStream
        || observation.provider_detail.is_some() && observation.stream_detail.is_some()
        // The legacy (non-scoped) room protocols this once scoped a failure
        // detail to are deleted (`LocalDiagnosticProtocol`'s own doc
        // comment), so no protocol can ever carry one any more.
        || observation.room_sync_failure.is_some()
    {
        return Err(LocalDiagnosticStoreError::InvalidObservation);
    }
    if observation.stream_detail.is_some_and(|detail| {
        detail.session_id.as_bytes().iter().all(|byte| *byte == 0)
            || detail
                .authorized_peer_account_id
                .as_bytes()
                .iter()
                .all(|byte| *byte == 0)
    }) {
        return Err(LocalDiagnosticStoreError::InvalidObservation);
    }
    Ok(())
}

fn validate_record(
    observation: LocalDiagnosticObservation,
    friend_packet_failure: Option<LocalDiagnosticFriendPacketFailure>,
) -> Result<(), LocalDiagnosticStoreError> {
    validate_observation(observation)?;
    if friend_packet_failure.is_some()
        && (observation.protocol != LocalDiagnosticProtocol::FriendPacket
            || observation.direction != LocalDiagnosticDirection::Inbound
            || observation.outcome != LocalDiagnosticOutcome::Rejected
            || observation.room_sync_failure.is_some())
    {
        return Err(LocalDiagnosticStoreError::InvalidObservation);
    }
    Ok(())
}

fn decode_friend_packet_failure(
    protocol: LocalDiagnosticProtocol,
    bytes: [u8; 2],
) -> Result<Option<LocalDiagnosticFriendPacketFailure>, LocalDiagnosticStoreError> {
    if protocol != LocalDiagnosticProtocol::FriendPacket {
        return Ok(None);
    }
    let failure = match u16::from_be_bytes(bytes) {
        0 => return Ok(None),
        1 => LocalDiagnosticFriendPacketFailure::Carrier,
        2 => LocalDiagnosticFriendPacketFailure::ManifestProof,
        3 => LocalDiagnosticFriendPacketFailure::SenderAuthority,
        4 => LocalDiagnosticFriendPacketFailure::DeviceRoute,
        5 => LocalDiagnosticFriendPacketFailure::PacketCrypto,
        6 => LocalDiagnosticFriendPacketFailure::Payload,
        7 => LocalDiagnosticFriendPacketFailure::DurableIngress,
        8 => LocalDiagnosticFriendPacketFailure::LocalAuthority,
        9 => LocalDiagnosticFriendPacketFailure::Receipt,
        _ => {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "friend-packet diagnostic failure is invalid",
            ));
        }
    };
    Ok(Some(failure))
}

const fn stream_transport_path_tag(value: LocalDiagnosticStreamTransportPath) -> u8 {
    match value {
        LocalDiagnosticStreamTransportPath::Unknown => 1,
        LocalDiagnosticStreamTransportPath::Direct => 2,
        LocalDiagnosticStreamTransportPath::Relay => 3,
    }
}

fn decode_stream_transport_path(
    tag: u8,
) -> Result<LocalDiagnosticStreamTransportPath, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticStreamTransportPath::Unknown),
        2 => Ok(LocalDiagnosticStreamTransportPath::Direct),
        3 => Ok(LocalDiagnosticStreamTransportPath::Relay),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "stream transport path is invalid",
        )),
    }
}

const fn direction_tag(value: LocalDiagnosticDirection) -> u8 {
    match value {
        LocalDiagnosticDirection::Inbound => 1,
        LocalDiagnosticDirection::Outbound => 2,
        LocalDiagnosticDirection::Internal => 3,
    }
}

fn decode_direction(tag: u8) -> Result<LocalDiagnosticDirection, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticDirection::Inbound),
        2 => Ok(LocalDiagnosticDirection::Outbound),
        3 => Ok(LocalDiagnosticDirection::Internal),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic direction is invalid",
        )),
    }
}

const fn protocol_tag(value: LocalDiagnosticProtocol) -> u8 {
    match value {
        LocalDiagnosticProtocol::FriendRequest => 1,
        LocalDiagnosticProtocol::FriendPacket => 2,
        LocalDiagnosticProtocol::DeviceSync => 3,
        LocalDiagnosticProtocol::Pairing => 4,
        LocalDiagnosticProtocol::DeviceCatalog => 5,
        LocalDiagnosticProtocol::ManifestRefresh => 6,
        LocalDiagnosticProtocol::PeerGovernance => 7,
        LocalDiagnosticProtocol::Mailbox => 8,
        LocalDiagnosticProtocol::Resolver => 9,
        // 10-12: reserved, formerly RoomLive/RoomSync/RoomBootstrap. Never
        // reassign -- an old persisted record may still carry one of these
        // tags, and it must keep decoding to "invalid", not to whatever
        // protocol takes the number next.
        LocalDiagnosticProtocol::ContentProvider => 13,
        LocalDiagnosticProtocol::ByteStream => 14,
        LocalDiagnosticProtocol::LiveAudio => 15,
        LocalDiagnosticProtocol::AccountRecovery => 16,
        LocalDiagnosticProtocol::DmHistory => 20,
        LocalDiagnosticProtocol::ProfilePhoto => 21,
        LocalDiagnosticProtocol::AccountBackup => 22,
        // 17-19: reserved, formerly RoomSiblingBootstrap/
        // RoomTerminalGovernance/RoomJoin. Same rule as 10-12 above.
    }
}

fn decode_protocol(tag: u8) -> Result<LocalDiagnosticProtocol, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticProtocol::FriendRequest),
        2 => Ok(LocalDiagnosticProtocol::FriendPacket),
        3 => Ok(LocalDiagnosticProtocol::DeviceSync),
        4 => Ok(LocalDiagnosticProtocol::Pairing),
        5 => Ok(LocalDiagnosticProtocol::DeviceCatalog),
        6 => Ok(LocalDiagnosticProtocol::ManifestRefresh),
        7 => Ok(LocalDiagnosticProtocol::PeerGovernance),
        8 => Ok(LocalDiagnosticProtocol::Mailbox),
        9 => Ok(LocalDiagnosticProtocol::Resolver),
        // 10-12, 17-19: reserved, see `protocol_tag`.
        13 => Ok(LocalDiagnosticProtocol::ContentProvider),
        14 => Ok(LocalDiagnosticProtocol::ByteStream),
        15 => Ok(LocalDiagnosticProtocol::LiveAudio),
        16 => Ok(LocalDiagnosticProtocol::AccountRecovery),
        20 => Ok(LocalDiagnosticProtocol::DmHistory),
        21 => Ok(LocalDiagnosticProtocol::ProfilePhoto),
        22 => Ok(LocalDiagnosticProtocol::AccountBackup),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic protocol is invalid",
        )),
    }
}

const fn outcome_tag(value: LocalDiagnosticOutcome) -> u8 {
    match value {
        LocalDiagnosticOutcome::Connected => 1,
        LocalDiagnosticOutcome::Accepted => 2,
        LocalDiagnosticOutcome::Rejected => 3,
        LocalDiagnosticOutcome::Malformed => 4,
        LocalDiagnosticOutcome::InvalidSignature => 5,
        LocalDiagnosticOutcome::TimedOut => 6,
        LocalDiagnosticOutcome::RateLimited => 7,
        LocalDiagnosticOutcome::RetryScheduled => 8,
        LocalDiagnosticOutcome::TransportError => 9,
        LocalDiagnosticOutcome::Progress => 10,
        LocalDiagnosticOutcome::Completed => 11,
        LocalDiagnosticOutcome::Cancelled => 12,
        LocalDiagnosticOutcome::AuthorityRecoveryRequired => 13,
        LocalDiagnosticOutcome::AuthorityUnavailable => 14,
        LocalDiagnosticOutcome::AuthorityConflict => 15,
    }
}

fn decode_outcome(tag: u8) -> Result<LocalDiagnosticOutcome, LocalDiagnosticStoreError> {
    match tag {
        1 => Ok(LocalDiagnosticOutcome::Connected),
        2 => Ok(LocalDiagnosticOutcome::Accepted),
        3 => Ok(LocalDiagnosticOutcome::Rejected),
        4 => Ok(LocalDiagnosticOutcome::Malformed),
        5 => Ok(LocalDiagnosticOutcome::InvalidSignature),
        6 => Ok(LocalDiagnosticOutcome::TimedOut),
        7 => Ok(LocalDiagnosticOutcome::RateLimited),
        8 => Ok(LocalDiagnosticOutcome::RetryScheduled),
        9 => Ok(LocalDiagnosticOutcome::TransportError),
        10 => Ok(LocalDiagnosticOutcome::Progress),
        11 => Ok(LocalDiagnosticOutcome::Completed),
        12 => Ok(LocalDiagnosticOutcome::Cancelled),
        13 => Ok(LocalDiagnosticOutcome::AuthorityRecoveryRequired),
        14 => Ok(LocalDiagnosticOutcome::AuthorityUnavailable),
        15 => Ok(LocalDiagnosticOutcome::AuthorityConflict),
        _ => Err(LocalDiagnosticStoreError::Corrupt(
            "diagnostic outcome is invalid",
        )),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDiagnosticStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("local diagnostic sequence is exhausted")]
    SequenceExhausted,
    #[error("recent local diagnostic limit must be at most 50")]
    InvalidLimit,
    #[error("local diagnostic protocol and provider detail must agree")]
    InvalidObservation,
    #[error("local diagnostic repository is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(LocalDiagnosticStoreError);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_tags_are_stable_and_retired_tags_stay_refused() {
        let old = [
            (LocalDiagnosticProtocol::FriendRequest, 1),
            (LocalDiagnosticProtocol::FriendPacket, 2),
            (LocalDiagnosticProtocol::DeviceSync, 3),
            (LocalDiagnosticProtocol::Pairing, 4),
            (LocalDiagnosticProtocol::DeviceCatalog, 5),
            (LocalDiagnosticProtocol::ManifestRefresh, 6),
            (LocalDiagnosticProtocol::PeerGovernance, 7),
            (LocalDiagnosticProtocol::Mailbox, 8),
            (LocalDiagnosticProtocol::Resolver, 9),
            (LocalDiagnosticProtocol::ContentProvider, 13),
            (LocalDiagnosticProtocol::ByteStream, 14),
            (LocalDiagnosticProtocol::LiveAudio, 15),
            (LocalDiagnosticProtocol::AccountRecovery, 16),
        ];
        for (protocol, tag) in old {
            assert_eq!(protocol_tag(protocol), tag);
            assert_eq!(decode_protocol(tag).unwrap(), protocol);
        }
        // Tags 10-12 and 17-19 belonged to retired room protocols: they stay
        // refused and are never reassigned.
        for reserved in [10, 11, 12, 17, 18, 19] {
            assert!(matches!(
                decode_protocol(reserved),
                Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic protocol is invalid"
                ))
            ));
        }
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::DmHistory), 20);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::ProfilePhoto), 21);
        assert_eq!(
            decode_protocol(21).unwrap(),
            LocalDiagnosticProtocol::ProfilePhoto
        );
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::AccountBackup), 22);
        assert_eq!(
            decode_protocol(22).unwrap(),
            LocalDiagnosticProtocol::AccountBackup
        );
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::DmHistory,
            outcome: LocalDiagnosticOutcome::TimedOut,
            room_sync_failure: None,
            byte_count: 1,
            provider_detail: None,
            stream_detail: None,
        };
        let account = AccountId::from_bytes([18; 32]);
        let encoded = encode_record(10, observation, None);
        let decoded = decode_record(account, &diagnostic_key(account, 45), &encoded).unwrap();
        assert_eq!(decoded.observation, observation);
        assert_eq!(decoded.occurred_at_ms, 10);
        assert_eq!(decoded.sequence, 45);
    }

    #[test]
    fn fixed_record_codec_matches_golden_bytes() {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::DeviceSync,
            outcome: LocalDiagnosticOutcome::TimedOut,
            room_sync_failure: None,
            byte_count: 0x0102_0304_0506_0708,
            provider_detail: None,
            stream_detail: None,
        };
        let encoded = encode_record(0x1112_1314_1516_1718, observation, None);
        assert_eq!(
            encoded,
            [
                0, 1, 17, 18, 19, 20, 21, 22, 23, 24, 2, 3, 6, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                145, 124, 123, 1, 156, 21, 61, 29, 237, 238, 247, 130, 197, 230, 125, 107, 223, 69,
                198, 4, 47, 144, 64, 102, 67, 203, 128, 209, 205, 3, 147, 120,
            ]
        );
        let account_id = AccountId::from_bytes([7; 32]);
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 9), &encoded).unwrap(),
            LocalDiagnosticRecord {
                sequence: 9,
                occurred_at_ms: 0x1112_1314_1516_1718,
                observation,
                friend_packet_failure: None,
            }
        );
    }

    #[test]
    fn friend_packet_failure_round_trips_and_is_protocol_scoped() {
        let account_id = AccountId::from_bytes([9; 32]);
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::FriendPacket,
            outcome: LocalDiagnosticOutcome::Rejected,
            room_sync_failure: None,
            byte_count: 64,
            provider_detail: None,
            stream_detail: None,
        };
        let failures = [
            LocalDiagnosticFriendPacketFailure::Carrier,
            LocalDiagnosticFriendPacketFailure::ManifestProof,
            LocalDiagnosticFriendPacketFailure::SenderAuthority,
            LocalDiagnosticFriendPacketFailure::DeviceRoute,
            LocalDiagnosticFriendPacketFailure::PacketCrypto,
            LocalDiagnosticFriendPacketFailure::Payload,
            LocalDiagnosticFriendPacketFailure::DurableIngress,
            LocalDiagnosticFriendPacketFailure::LocalAuthority,
            LocalDiagnosticFriendPacketFailure::Receipt,
        ];

        for (offset, failure) in failures.into_iter().enumerate() {
            let sequence = u64::try_from(offset + 1).unwrap();
            let encoded = encode_record(17, observation, Some(failure));
            assert_eq!(&encoded[14..16], &failure.code().to_be_bytes());
            let record =
                decode_record(account_id, &diagnostic_key(account_id, sequence), &encoded).unwrap();
            assert_eq!(record.observation, observation);
            assert_eq!(record.friend_packet_failure, Some(failure));
        }

        let mut invalid_code = encode_record(
            17,
            observation,
            Some(LocalDiagnosticFriendPacketFailure::Receipt),
        );
        invalid_code[14..16].copy_from_slice(&10_u16.to_be_bytes());
        refresh_checksum(&mut invalid_code);
        assert!(matches!(
            decode_record(account_id, &diagnostic_key(account_id, 10), &invalid_code),
            Err(LocalDiagnosticStoreError::Corrupt(
                "friend-packet diagnostic failure is invalid"
            ))
        ));

        let mut wrong_protocol = encode_record(
            17,
            observation,
            Some(LocalDiagnosticFriendPacketFailure::Carrier),
        );
        wrong_protocol[11] = protocol_tag(LocalDiagnosticProtocol::DeviceSync);
        refresh_checksum(&mut wrong_protocol);
        assert!(matches!(
            decode_record(account_id, &diagnostic_key(account_id, 11), &wrong_protocol),
            Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic absent provider field is nonzero"
            ))
        ));

        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let accepted = LocalDiagnosticObservation {
            outcome: LocalDiagnosticOutcome::Accepted,
            ..observation
        };
        assert!(matches!(
            store.local_diagnostics().append_friend_packet_rejection(
                account_id,
                17,
                accepted,
                LocalDiagnosticFriendPacketFailure::Carrier,
            ),
            Err(LocalDiagnosticStoreError::InvalidObservation)
        ));
    }

    #[test]
    fn provider_record_codec_matches_golden_bytes() {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::ContentProvider,
            outcome: LocalDiagnosticOutcome::Accepted,
            room_sync_failure: None,
            byte_count: 0x2122_2324_2526_2728,
            provider_detail: Some(LocalDiagnosticProviderDetail {
                content_id_prefix: Some([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38]),
                ciphertext_hash_prefix: [0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48],
                endpoint_id_prefix: Some([0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58]),
                authorized_peer_account_id: Some(AccountId::from_bytes([0x61; 32])),
            }),
            stream_detail: None,
        };
        let encoded = encode_record(0x1112_1314_1516_1718, observation, None);
        assert_eq!(
            encoded,
            [
                0, 1, 17, 18, 19, 20, 21, 22, 23, 24, 1, 13, 2, 15, 0, 0, 33, 34, 35, 36, 37, 38,
                39, 40, 49, 50, 51, 52, 53, 54, 55, 56, 65, 66, 67, 68, 69, 70, 71, 72, 81, 82, 83,
                84, 85, 86, 87, 88, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97,
                97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 134, 4, 248, 231,
                119, 212, 19, 15, 207, 146, 231, 102, 69, 148, 234, 246, 67, 62, 11, 118, 7, 28,
                66, 176, 26, 234, 198, 236, 25, 20, 242, 139,
            ]
        );
        let account_id = AccountId::from_bytes([7; 32]);
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 9), &encoded).unwrap(),
            LocalDiagnosticRecord {
                sequence: 9,
                occurred_at_ms: 0x1112_1314_1516_1718,
                observation,
                friend_packet_failure: None,
            }
        );
    }

    #[test]
    fn stream_record_codec_round_trips_redacted_detail() {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::ByteStream,
            outcome: LocalDiagnosticOutcome::Progress,
            room_sync_failure: None,
            byte_count: 4_096,
            provider_detail: None,
            stream_detail: Some(LocalDiagnosticStreamDetail {
                session_id: StreamSessionId::from_bytes([1; 16]),
                lane: Some(StreamLane::OFFERER_TO_ANSWERER),
                transport_path: LocalDiagnosticStreamTransportPath::Relay,
                endpoint_id_prefix: [2; 8],
                authorized_peer_account_id: AccountId::from_bytes([3; 32]),
            }),
        };
        let encoded = encode_record(99, observation, None);
        let account_id = AccountId::from_bytes([7; 32]);
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 9), &encoded).unwrap(),
            LocalDiagnosticRecord {
                sequence: 9,
                occurred_at_ms: 99,
                observation,
                friend_packet_failure: None,
            }
        );
        assert_eq!(encoded[13], STREAM_DETAIL_PRESENT);
        assert_eq!(encoded[14], StreamLane::OFFERER_TO_ANSWERER.code());
        assert_eq!(encoded[15], 3);
    }

    #[test]
    fn observation_requires_provider_detail_only_for_provider_protocol() {
        let mut observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Internal,
            protocol: LocalDiagnosticProtocol::ContentProvider,
            outcome: LocalDiagnosticOutcome::Rejected,
            room_sync_failure: None,
            byte_count: 0,
            provider_detail: None,
            stream_detail: None,
        };
        assert!(matches!(
            validate_observation(observation),
            Err(LocalDiagnosticStoreError::InvalidObservation)
        ));
        observation.protocol = LocalDiagnosticProtocol::FriendPacket;
        observation.provider_detail = Some(LocalDiagnosticProviderDetail {
            content_id_prefix: None,
            ciphertext_hash_prefix: [1; 8],
            endpoint_id_prefix: None,
            authorized_peer_account_id: None,
        });
        assert!(matches!(
            validate_observation(observation),
            Err(LocalDiagnosticStoreError::InvalidObservation)
        ));
    }

    #[test]
    fn record_codec_rejects_reserved_flags_and_nonzero_absent_fields() {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Internal,
            protocol: LocalDiagnosticProtocol::FriendPacket,
            outcome: LocalDiagnosticOutcome::Accepted,
            room_sync_failure: None,
            byte_count: 1,
            provider_detail: None,
            stream_detail: None,
        };
        let account_id = AccountId::from_bytes([7; 32]);
        let key = diagnostic_key(account_id, 1);

        for offset in [13, 14, 24] {
            let mut encoded = encode_record(1, observation, None);
            encoded[offset] = if offset == 13 { 0x80 } else { 1 };
            refresh_checksum(&mut encoded);
            assert!(matches!(
                decode_record(account_id, &key, &encoded),
                Err(LocalDiagnosticStoreError::Corrupt(_))
            ));
        }
    }

    fn refresh_checksum(encoded: &mut [u8; RECORD_BYTES]) {
        let checksum = blake3::derive_key(CHECKSUM_CONTEXT, &encoded[..RECORD_BODY_BYTES]);
        encoded[RECORD_BODY_BYTES..].copy_from_slice(&checksum);
    }

    const ACCOUNT: AccountId = AccountId::from_bytes([21; 32]);

    fn served(byte_count: u64) -> LocalDiagnosticObservation {
        LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::Mailbox,
            outcome: LocalDiagnosticOutcome::Completed,
            room_sync_failure: None,
            byte_count,
            provider_detail: None,
            stream_detail: None,
        }
    }

    /// The sequences of `account`'s rows on disk, read past the records held
    /// in memory.
    fn stored_sequences(store: &Store, account: AccountId) -> Vec<u64> {
        let database = store.database();
        let read = database.begin_read().unwrap();
        let diagnostics = read.open_table(schema::LOCAL_DIAGNOSTICS).unwrap();
        let (start, end) = account_range(account);
        diagnostics
            .range(start.as_slice()..=end.as_slice())
            .unwrap()
            .map(|entry| decode_key(entry.unwrap().0.value()).unwrap().1)
            .collect()
    }

    /// Records are held in memory and reach the store together, in one
    /// commit, once [`LOCAL_DIAGNOSTIC_FLUSH_RECORDS`] are held, with their
    /// sequences as if each were written alone.
    #[test]
    fn held_records_reach_the_store_together_at_the_count() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let count = LOCAL_DIAGNOSTIC_FLUSH_RECORDS as u64;
        for marker in 1..count {
            let record = store
                .local_diagnostics()
                .append(ACCOUNT, marker, served(marker))
                .unwrap();
            assert_eq!(record.sequence, marker);
        }
        assert!(stored_sequences(&store, ACCOUNT).is_empty());
        assert!(!store.local_diagnostics_due());

        store
            .local_diagnostics()
            .append(ACCOUNT, count, served(count))
            .unwrap();
        assert_eq!(
            stored_sequences(&store, ACCOUNT),
            (1..=count).collect::<Vec<_>>()
        );
        audit(&store.database()).unwrap();
    }

    /// A record held [`LOCAL_DIAGNOSTIC_FLUSH_INTERVAL`] is due: the relayed
    /// flusher's tick writes it, and nothing before then.
    #[test]
    fn held_records_are_written_once_the_interval_passed() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .local_diagnostics()
            .append(ACCOUNT, 1, served(1))
            .unwrap();
        store.flush_local_diagnostics_if_due().unwrap();
        assert!(stored_sequences(&store, ACCOUNT).is_empty());

        store.local_diagnostic_buffer.lock().since =
            Instant::now().checked_sub(LOCAL_DIAGNOSTIC_FLUSH_INTERVAL);
        assert!(store.local_diagnostics_due());
        store.flush_local_diagnostics_if_due().unwrap();
        assert_eq!(stored_sequences(&store, ACCOUNT), vec![1]);
        assert!(!store.local_diagnostics_due());

        // The next record after the interval writes itself.
        store
            .local_diagnostics()
            .append(ACCOUNT, 2, served(2))
            .unwrap();
        store.local_diagnostic_buffer.lock().since =
            Instant::now().checked_sub(LOCAL_DIAGNOSTIC_FLUSH_INTERVAL);
        store
            .local_diagnostics()
            .append(ACCOUNT, 3, served(3))
            .unwrap();
        assert_eq!(stored_sequences(&store, ACCOUNT), vec![1, 2, 3]);
    }

    /// Every read writes the records held first, so it sees them; the
    /// store's clean close writes what is held then.
    #[test]
    fn a_reader_sees_the_records_held_and_the_close_writes_them() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        for marker in 1..=3 {
            store
                .local_diagnostics()
                .append(ACCOUNT, marker, served(marker))
                .unwrap();
        }
        assert!(stored_sequences(&store, ACCOUNT).is_empty());
        let recent = store.local_diagnostics().recent(ACCOUNT, 3).unwrap();
        assert_eq!(
            recent
                .iter()
                .map(|record| record.sequence)
                .collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        for marker in 4..=5 {
            store
                .local_diagnostics()
                .append(ACCOUNT, marker, served(marker))
                .unwrap();
        }
        assert_eq!(
            store.local_diagnostics().retained_count(ACCOUNT).unwrap(),
            5
        );
        store
            .local_diagnostics()
            .append(ACCOUNT, 6, served(6))
            .unwrap();
        drop(store);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            stored_sequences(&store, ACCOUNT),
            (1..=6).collect::<Vec<_>>()
        );
        audit(&store.database()).unwrap();
    }

    /// While the records held cannot be written, records are held up to the
    /// bound and one more is refused, so no sequence is ever skipped; once
    /// the disk has room again, every one taken reaches the store in order.
    #[test]
    fn a_failing_write_holds_records_up_to_the_bound_and_skips_no_sequence() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let temp = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(temp.path(), Arc::clone(&full)).unwrap();
        full.store(true, Ordering::Release);
        let bound = MAX_PENDING_LOCAL_DIAGNOSTICS as u64;
        for marker in 1..=bound {
            let record = store
                .local_diagnostics()
                .append(ACCOUNT, marker, served(marker))
                .unwrap();
            assert_eq!(record.sequence, marker);
        }
        assert!(
            store
                .local_diagnostics()
                .append(ACCOUNT, bound + 1, served(bound + 1))
                .is_err()
        );

        full.store(false, Ordering::Release);
        // A reopen that failed waits its backoff (250 ms at first): bounded.
        let deadline = Instant::now() + Duration::from_secs(10);
        let record = loop {
            match store
                .local_diagnostics()
                .append(ACCOUNT, bound + 1, served(bound + 1))
            {
                Ok(record) => break record,
                Err(error) => {
                    assert!(
                        Instant::now() < deadline,
                        "writes never worked again: {error:?}"
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        };
        assert_eq!(record.sequence, bound + 1);
        assert_eq!(
            store.local_diagnostics().retained_count(ACCOUNT).unwrap(),
            usize::try_from(bound + 1).unwrap()
        );
        assert_eq!(
            stored_sequences(&store, ACCOUNT),
            (1..=bound + 1).collect::<Vec<_>>()
        );
        audit(&store.database()).unwrap();
    }
}
