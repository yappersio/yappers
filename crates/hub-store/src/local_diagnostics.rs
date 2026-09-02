//! Bounded, redacted device-local transport diagnostics.

use std::collections::BTreeMap;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDiagnosticDirection {
    Inbound,
    Outbound,
    Internal,
}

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
    RoomLive,
    RoomSync,
    RoomBootstrap,
    ContentProvider,
    ByteStream,
    LiveAudio,
    AccountRecovery,
    RoomSiblingBootstrap,
    RoomTerminalGovernance,
    RoomJoin,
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
    const fn is_sibling(self) -> bool {
        matches!(self as u16, 120..=155 | 165..=220 | 228..=251)
    }

    const fn accepts_outcome(self, outcome: LocalDiagnosticOutcome) -> bool {
        match self {
            Self::SessionDocumentMissingDependencies
            | Self::SessionDocumentRemoteHeadsMismatch
            | Self::SessionDocumentConcurrentChange
            | Self::SessionDocumentSessionSnapshotChanged
            | Self::SessionDocumentRegistryRevisionChanged
            | Self::SessionDocumentCommitRevisionConflict
            | Self::SessionDocumentPeerStateConflict
            | Self::SessionDocumentSegmentAlreadyAccepted
            | Self::SessionDocumentNoNewOperations
            | Self::SessionDocumentPendingRetentionConflict => {
                matches!(outcome, LocalDiagnosticOutcome::RetryScheduled)
            }
            Self::SessionDocumentScope
            | Self::SessionDocumentMalformed
            | Self::SessionDocumentStore
            | Self::SessionDocumentEngine => {
                matches!(outcome, LocalDiagnosticOutcome::Rejected)
            }
            Self::SessionDocumentAuthority => matches!(
                outcome,
                LocalDiagnosticOutcome::AuthorityUnavailable
                    | LocalDiagnosticOutcome::AuthorityConflict
            ),
            Self::SessionDocumentBudget => matches!(
                outcome,
                LocalDiagnosticOutcome::Rejected | LocalDiagnosticOutcome::TimedOut
            ),
            _ => true,
        }
    }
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
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        let previous_sequence;
        let sequence;
        {
            let mut allocators = write
                .open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)
                .map_err(StoreError::from)?;
            previous_sequence = allocators
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_allocator(value.value()))
                .transpose()?
                .unwrap_or(0);
            sequence = previous_sequence
                .checked_add(1)
                .ok_or(LocalDiagnosticStoreError::SequenceExhausted)?;
            let encoded = encode_allocator(sequence);
            allocators
                .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        {
            let mut diagnostics = write
                .open_table(schema::LOCAL_DIAGNOSTICS)
                .map_err(StoreError::from)?;
            if previous_sequence > 0 {
                let latest_key = diagnostic_key(account_id, previous_sequence);
                let latest = diagnostics
                    .get(latest_key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value().to_vec())
                    .ok_or(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic allocator has no latest record",
                    ))?;
                decode_record(account_id, latest_key.as_slice(), &latest)?;
            }
            if previous_sequence >= MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 {
                let oldest_sequence =
                    previous_sequence - MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT as u64 + 1;
                let oldest_key = diagnostic_key(account_id, oldest_sequence);
                if diagnostics
                    .remove(oldest_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_none()
                {
                    return Err(LocalDiagnosticStoreError::Corrupt(
                        "diagnostic retained suffix is incomplete",
                    ));
                }
            }
            let key = diagnostic_key(account_id, sequence);
            if diagnostics
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic allocator reused a sequence",
                ));
            }
            let encoded = encode_record(occurred_at_ms, observation, friend_packet_failure);
            diagnostics
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(LocalDiagnosticRecord {
            sequence,
            occurred_at_ms,
            observation,
            friend_packet_failure,
        })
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        let mut scanned = 0_usize;
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut records = Vec::new();
        let mut scanned = 0_usize;
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let diagnostics = read
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .map_err(StoreError::from)?;
        let (start, end) = account_range(account_id);
        let mut count = 0_usize;
        for entry in diagnostics
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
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
    let read = database.begin_read().map_err(StoreError::from)?;
    let allocators = read
        .open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)
        .map_err(StoreError::from)?;
    let mut allocated = BTreeMap::new();
    for entry in allocators.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic allocator key is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(key.value().try_into().expect("account id"));
        allocated.insert(account_id, decode_allocator(value.value())?);
    }

    let diagnostics = read
        .open_table(schema::LOCAL_DIAGNOSTICS)
        .map_err(StoreError::from)?;
    #[derive(Clone, Copy, Default)]
    struct Suffix {
        first: u64,
        last: u64,
        count: usize,
    }

    let mut suffixes = BTreeMap::<AccountId, Suffix>::new();
    for entry in diagnostics.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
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
        room_sync_failure: decode_room_sync_failure(protocol, scoped_failure)?,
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
    if !matches!(
        protocol,
        LocalDiagnosticProtocol::FriendPacket
            | LocalDiagnosticProtocol::RoomSync
            | LocalDiagnosticProtocol::RoomSiblingBootstrap
    ) && body[14..16] != [0; 2]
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
        || observation.room_sync_failure.is_some_and(|failure| {
            matches!(
                observation.protocol,
                LocalDiagnosticProtocol::RoomSiblingBootstrap
            ) != failure.is_sibling()
                || !matches!(
                    observation.protocol,
                    LocalDiagnosticProtocol::RoomSync
                        | LocalDiagnosticProtocol::RoomSiblingBootstrap
                )
                || !failure.accepts_outcome(observation.outcome)
        })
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

fn decode_room_sync_failure(
    protocol: LocalDiagnosticProtocol,
    bytes: [u8; 2],
) -> Result<Option<LocalDiagnosticRoomSyncFailure>, LocalDiagnosticStoreError> {
    let tag = u16::from_be_bytes(bytes);
    if !matches!(
        protocol,
        LocalDiagnosticProtocol::RoomSync | LocalDiagnosticProtocol::RoomSiblingBootstrap
    ) {
        return Ok(None);
    }
    let failure = match tag {
        0 => return Ok(None),
        1 => LocalDiagnosticRoomSyncFailure::ConnectionAuthority,
        2 => LocalDiagnosticRoomSyncFailure::ConnectionServiceRejected,
        3 => LocalDiagnosticRoomSyncFailure::ConnectionServiceUnavailable,
        4 => LocalDiagnosticRoomSyncFailure::ConnectionTransport,
        5 => LocalDiagnosticRoomSyncFailure::ConnectionConnect,
        6 => LocalDiagnosticRoomSyncFailure::ConnectionStream,
        7 => LocalDiagnosticRoomSyncFailure::ConnectionFrame,
        8 => LocalDiagnosticRoomSyncFailure::ConnectionProtocol,
        9 => LocalDiagnosticRoomSyncFailure::ConnectionIo,
        10 => LocalDiagnosticRoomSyncFailure::SessionInvalidBudget,
        11 => LocalDiagnosticRoomSyncFailure::SessionInvalidSelection,
        12 => LocalDiagnosticRoomSyncFailure::SessionInventoryRevisionChanged,
        13 => LocalDiagnosticRoomSyncFailure::SessionInvalidRecoveryInventory,
        14 => LocalDiagnosticRoomSyncFailure::SessionInvalidLocalHeads,
        15 => LocalDiagnosticRoomSyncFailure::SessionInvalidContentProviderRequest,
        16 => LocalDiagnosticRoomSyncFailure::SessionUnexpectedRecord,
        17 => LocalDiagnosticRoomSyncFailure::SessionAuthorityRecoveryRequired,
        18 => LocalDiagnosticRoomSyncFailure::SessionForwardAuthorityRecoveryRequired,
        19 => LocalDiagnosticRoomSyncFailure::SessionLocalIdentityUnavailable,
        20 => LocalDiagnosticRoomSyncFailure::SessionInvalidLocalAuthorityEvidence,
        21 => LocalDiagnosticRoomSyncFailure::SessionAuthorityRecordLimit,
        22 => LocalDiagnosticRoomSyncFailure::SessionInvalidReceivedAuthoritySet,
        23 => LocalDiagnosticRoomSyncFailure::SessionCurrentAuthorityTransferChanged,
        24 => LocalDiagnosticRoomSyncFailure::SessionInvalidReceivedAuthority,
        25 => LocalDiagnosticRoomSyncFailure::SessionAccountAuthorityUnavailable,
        26 => LocalDiagnosticRoomSyncFailure::SessionMissingAuthorityRecoveryTarget,
        27 => LocalDiagnosticRoomSyncFailure::SessionMultipleAuthorityRecoveryTargets,
        28 => LocalDiagnosticRoomSyncFailure::SessionMutualAuthorityRecoveryRequired,
        29 => LocalDiagnosticRoomSyncFailure::SessionBudgetExceeded,
        30 => LocalDiagnosticRoomSyncFailure::SessionInvalidAutomergeMessage,
        31 => LocalDiagnosticRoomSyncFailure::SessionForwardProviderMutation,
        32 => LocalDiagnosticRoomSyncFailure::SessionIo,
        33 => LocalDiagnosticRoomSyncFailure::SessionScheduledAuthorityChanged,
        34 => LocalDiagnosticRoomSyncFailure::SessionScheduledLeaseChanged,
        35 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthority,
        36 => LocalDiagnosticRoomSyncFailure::SessionInventory,
        37 => LocalDiagnosticRoomSyncFailure::SessionRecord,
        38 => LocalDiagnosticRoomSyncFailure::SessionAuthorityEvidence,
        39 => LocalDiagnosticRoomSyncFailure::SessionAuthorityTransfer,
        40 => LocalDiagnosticRoomSyncFailure::SessionAccountAuthority,
        41 => LocalDiagnosticRoomSyncFailure::SessionAccountAuthorityStore,
        42 => LocalDiagnosticRoomSyncFailure::SessionManifestAuthority,
        43 => LocalDiagnosticRoomSyncFailure::SessionEntropy,
        44 => LocalDiagnosticRoomSyncFailure::SessionRoomFreeze,
        45 => LocalDiagnosticRoomSyncFailure::SessionRoomGenesisFreeze,
        46 => LocalDiagnosticRoomSyncFailure::SessionManifestStore,
        47 => LocalDiagnosticRoomSyncFailure::SessionStore,
        60 => LocalDiagnosticRoomSyncFailure::RepeatedInventoryCursor,
        61 => LocalDiagnosticRoomSyncFailure::NonProgressInventoryCursor,
        62 => LocalDiagnosticRoomSyncFailure::SessionLimitExceeded,
        63 => LocalDiagnosticRoomSyncFailure::AggregateOverflow,
        64 => LocalDiagnosticRoomSyncFailure::EqualityUnavailable,
        65 => LocalDiagnosticRoomSyncFailure::EqualityRevisionChanged,
        66 => LocalDiagnosticRoomSyncFailure::EqualityCatalogChanged,
        67 => LocalDiagnosticRoomSyncFailure::EqualityHeadsChanged,
        68 => LocalDiagnosticRoomSyncFailure::EqualitySnapshot,
        69 => LocalDiagnosticRoomSyncFailure::EqualityAuthority,
        70 => LocalDiagnosticRoomSyncFailure::SessionIoAuthority,
        71 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkTerminal,
        72 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkInvalidSession,
        73 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkWrongRoom,
        74 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkUnexpectedFlow,
        75 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkDuplicateOffer,
        76 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkInventoryOrder,
        77 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkInventoryExhausted,
        78 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkInvalidDocument,
        79 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkDocumentNotOffered,
        80 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkRecoveryPlanMismatch,
        81 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkDocumentNotSelected,
        82 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkBudgetExceeded,
        83 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkRecordLimit,
        84 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkNotConverged,
        85 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkSequenceExhausted,
        86 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkUnexpectedSequence,
        87 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkRecord,
        88 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkFrame,
        89 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkStream,
        90 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkAuthorityTransfer,
        91 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkResource,
        92 => LocalDiagnosticRoomSyncFailure::SessionIoInventory,
        93 => LocalDiagnosticRoomSyncFailure::SessionIoAdmission,
        94 => LocalDiagnosticRoomSyncFailure::SessionIoContentProvider,
        95 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfile,
        96 => LocalDiagnosticRoomSyncFailure::SessionIoRoomFreeze,
        97 => LocalDiagnosticRoomSyncFailure::SessionIoRecord,
        98 => LocalDiagnosticRoomSyncFailure::SessionIoUnexpectedRecoveryRecord,
        99 => LocalDiagnosticRoomSyncFailure::SessionIoInvalidMemberProfile,
        100 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileLocalIdentityMismatch,
        101 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileAccessDenied,
        102 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileAccountNotMember,
        103 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileAuthorityUnavailable,
        104 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileLocalProfileUnavailable,
        105 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileInvalid,
        106 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileProjectionChanged,
        107 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileAuthority,
        108 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileManifestAuthority,
        109 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileRoomAccountAuthority,
        110 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileAccountView,
        111 => LocalDiagnosticRoomSyncFailure::SessionIoMemberProfileCache,
        112 => LocalDiagnosticRoomSyncFailure::SessionIoNetworkTerminalScopeViolation,
        113 => LocalDiagnosticRoomSyncFailure::ConnectionSigning,
        114 => LocalDiagnosticRoomSyncFailure::SessionNetwork,
        115 => LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleAccountAuthority,
        116 => LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleRoomAuthority,
        120 => LocalDiagnosticRoomSyncFailure::SiblingPrepareAuthority,
        121 => LocalDiagnosticRoomSyncFailure::SiblingEstablishAuthority,
        122 => LocalDiagnosticRoomSyncFailure::SiblingEstablishConnect,
        123 => LocalDiagnosticRoomSyncFailure::SiblingEstablishStream,
        124 => LocalDiagnosticRoomSyncFailure::SiblingEstablishFrame,
        125 => LocalDiagnosticRoomSyncFailure::SiblingEstablishService,
        126 => LocalDiagnosticRoomSyncFailure::SiblingEstablishProtocol,
        127 => LocalDiagnosticRoomSyncFailure::SiblingEstablishIo,
        128 => LocalDiagnosticRoomSyncFailure::SiblingEstablishUnavailable,
        129 => LocalDiagnosticRoomSyncFailure::SiblingAttemptTimedOut,
        130 => LocalDiagnosticRoomSyncFailure::SiblingReceiverInvalidBudget,
        131 => LocalDiagnosticRoomSyncFailure::SiblingReceiverInvalidPlan,
        132 => LocalDiagnosticRoomSyncFailure::SiblingReceiverUnexpectedRecord,
        133 => LocalDiagnosticRoomSyncFailure::SiblingReceiverInvalidClosure,
        134 => LocalDiagnosticRoomSyncFailure::SiblingReceiverAuthorityRecordLimit,
        135 => LocalDiagnosticRoomSyncFailure::SiblingReceiverAuthorityTransfer,
        136 => LocalDiagnosticRoomSyncFailure::SiblingReceiverHeadMismatch,
        137 => LocalDiagnosticRoomSyncFailure::SiblingReceiverInstalledMismatch,
        138 => LocalDiagnosticRoomSyncFailure::SiblingReceiverChangeBudgetExceeded,
        139 => LocalDiagnosticRoomSyncFailure::SiblingReceiverInvalidAutomergeMessage,
        140 => LocalDiagnosticRoomSyncFailure::SiblingReceiverIoAuthority,
        141 => LocalDiagnosticRoomSyncFailure::SiblingReceiverIoProtocol,
        142 => LocalDiagnosticRoomSyncFailure::SiblingReceiverAuthorization,
        143 => LocalDiagnosticRoomSyncFailure::SiblingReceiverRecord,
        144 => LocalDiagnosticRoomSyncFailure::SiblingReceiverShape,
        145 => LocalDiagnosticRoomSyncFailure::SiblingReceiverCanonical,
        146 => LocalDiagnosticRoomSyncFailure::SiblingReceiverLimit,
        147 => LocalDiagnosticRoomSyncFailure::SiblingReceiverDocument,
        148 => LocalDiagnosticRoomSyncFailure::SiblingReceiverAdmission,
        149 => LocalDiagnosticRoomSyncFailure::SiblingReceiverRegistry,
        150 => LocalDiagnosticRoomSyncFailure::SiblingReceiverNetwork,
        151 => LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceAuthorityPages,
        152 => LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceVerifyProvider,
        153 => LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceAuthorizeProvider,
        154 => LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceRevalidate,
        155 => LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceSignReceiver,
        156 => LocalDiagnosticRoomSyncFailure::SessionDocumentMissingDependencies,
        157 => LocalDiagnosticRoomSyncFailure::SessionDocumentRemoteHeadsMismatch,
        158 => LocalDiagnosticRoomSyncFailure::SessionDocumentConcurrentChange,
        159 => LocalDiagnosticRoomSyncFailure::SessionDocumentScope,
        160 => LocalDiagnosticRoomSyncFailure::SessionDocumentMalformed,
        161 => LocalDiagnosticRoomSyncFailure::SessionDocumentAuthority,
        162 => LocalDiagnosticRoomSyncFailure::SessionDocumentBudget,
        163 => LocalDiagnosticRoomSyncFailure::SessionDocumentStore,
        164 => LocalDiagnosticRoomSyncFailure::SessionDocumentEngine,
        165 => LocalDiagnosticRoomSyncFailure::SiblingProviderCurrentAuthorityChanged,
        166 => LocalDiagnosticRoomSyncFailure::SiblingProviderPeerAuthorityInvalid,
        167 => LocalDiagnosticRoomSyncFailure::SiblingProviderManifest,
        168 => LocalDiagnosticRoomSyncFailure::SiblingProviderRoomAuthority,
        169 => LocalDiagnosticRoomSyncFailure::SiblingProviderRoomReference,
        170 => LocalDiagnosticRoomSyncFailure::SiblingProviderShape,
        171 => LocalDiagnosticRoomSyncFailure::SiblingProviderCrypto,
        172 => LocalDiagnosticRoomSyncFailure::SiblingProviderEntropy,
        173 => LocalDiagnosticRoomSyncFailure::SiblingProviderClock,
        174 => LocalDiagnosticRoomSyncFailure::SiblingProviderNonce,
        175 => LocalDiagnosticRoomSyncFailure::SiblingProviderRecoveryPlan,
        176 => LocalDiagnosticRoomSyncFailure::SiblingProviderPreparedStateChanged,
        177 => LocalDiagnosticRoomSyncFailure::SiblingProviderIntentUnavailable,
        178 => LocalDiagnosticRoomSyncFailure::SiblingProviderAccountViewUnavailable,
        179 => LocalDiagnosticRoomSyncFailure::SiblingProviderInvalidAccountView,
        180 => LocalDiagnosticRoomSyncFailure::SiblingProviderInvalidPrepared,
        181 => LocalDiagnosticRoomSyncFailure::SiblingProviderStore,
        182 => LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverHelloWrite,
        183 => LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverAuthorityPagesWrite,
        184 => LocalDiagnosticRoomSyncFailure::SiblingFrameProviderHelloRead,
        185 => LocalDiagnosticRoomSyncFailure::SiblingFrameProviderAuthorityPagesRead,
        186 => LocalDiagnosticRoomSyncFailure::SiblingFrameProviderProofRead,
        187 => LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverProofWrite,
        188 => LocalDiagnosticRoomSyncFailure::SiblingFrameReadyRead,
        189 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadTimeout,
        190 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadHeader,
        191 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadBody,
        192 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadUnexpectedMessageType,
        193 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadResource,
        194 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadMalformedFrame,
        195 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadCanonical,
        196 => LocalDiagnosticRoomSyncFailure::SiblingReadyReadUnexpectedWrite,
        197 => LocalDiagnosticRoomSyncFailure::SiblingProviderDriver,
        198 => LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidBudget,
        199 => LocalDiagnosticRoomSyncFailure::SiblingDriverLocalIdentityUnavailable,
        200 => LocalDiagnosticRoomSyncFailure::SiblingDriverSnapshotChanged,
        201 => LocalDiagnosticRoomSyncFailure::SiblingDriverDocumentLimit,
        202 => LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorityRecordLimit,
        203 => LocalDiagnosticRoomSyncFailure::SiblingDriverMissingProviderMessage,
        204 => LocalDiagnosticRoomSyncFailure::SiblingDriverUnexpectedRecord,
        205 => LocalDiagnosticRoomSyncFailure::SiblingDriverHeadMismatch,
        206 => LocalDiagnosticRoomSyncFailure::SiblingDriverInstalledMismatch,
        207 => LocalDiagnosticRoomSyncFailure::SiblingDriverChangeBudgetExceeded,
        208 => LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidAutomergeMessage,
        209 => LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidRetention,
        210 => LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidMetadataReceipt,
        211 => LocalDiagnosticRoomSyncFailure::SiblingDriverBootstrap,
        212 => LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorization,
        213 => LocalDiagnosticRoomSyncFailure::SiblingDriverIo,
        214 => LocalDiagnosticRoomSyncFailure::SiblingDriverCanonical,
        215 => LocalDiagnosticRoomSyncFailure::SiblingDriverRecord,
        216 => LocalDiagnosticRoomSyncFailure::SiblingDriverShape,
        217 => LocalDiagnosticRoomSyncFailure::SiblingDriverLimit,
        218 => LocalDiagnosticRoomSyncFailure::SiblingDriverDocument,
        219 => LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorityTransfer,
        220 => LocalDiagnosticRoomSyncFailure::SiblingDriverStore,
        221 => LocalDiagnosticRoomSyncFailure::SessionDocumentSessionSnapshotChanged,
        222 => LocalDiagnosticRoomSyncFailure::SessionDocumentRegistryRevisionChanged,
        223 => LocalDiagnosticRoomSyncFailure::SessionDocumentCommitRevisionConflict,
        224 => LocalDiagnosticRoomSyncFailure::SessionDocumentPeerStateConflict,
        225 => LocalDiagnosticRoomSyncFailure::SessionDocumentSegmentAlreadyAccepted,
        226 => LocalDiagnosticRoomSyncFailure::SessionDocumentNoNewOperations,
        227 => LocalDiagnosticRoomSyncFailure::SessionDocumentPendingRetentionConflict,
        228 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoAuthority,
        229 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoTerminal,
        230 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoInvalidSession,
        231 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoInstalledBindingMismatch,
        232 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoNotComplete,
        233 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoSequenceExhausted,
        234 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoRecord,
        235 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoFlow,
        236 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoFrame,
        237 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoStream,
        238 => LocalDiagnosticRoomSyncFailure::SiblingDriverIoResource,
        239 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowSessionState,
        240 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowScope,
        241 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowInventory,
        242 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowMetadataOrder,
        243 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowRetentionOrder,
        244 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowUnexpected,
        245 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowLimit,
        246 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowSequence,
        247 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowRecord,
        248 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowFrame,
        249 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowStream,
        250 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowAuthorityTransfer,
        251 => LocalDiagnosticRoomSyncFailure::SiblingDriverFlowResource,
        252 => LocalDiagnosticRoomSyncFailure::ConnectionConnectResource,
        253 => LocalDiagnosticRoomSyncFailure::ConnectionConnectTimeout,
        254 => LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohSetup,
        255 => LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohConnecting,
        256 => LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohConnection,
        257 => LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohOther,
        258 => LocalDiagnosticRoomSyncFailure::ConnectionFrameReadTimeout,
        259 => LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteTimeout,
        260 => LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderEarly,
        261 => LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderTransport,
        262 => LocalDiagnosticRoomSyncFailure::ConnectionFrameBodyEarly,
        263 => LocalDiagnosticRoomSyncFailure::ConnectionFrameBodyTransport,
        264 => LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteStopped,
        265 => LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteConnectionLost,
        266 => LocalDiagnosticRoomSyncFailure::ConnectionFrameUnexpectedMessageType,
        267 => LocalDiagnosticRoomSyncFailure::ConnectionFrameResource,
        268 => LocalDiagnosticRoomSyncFailure::ConnectionFrameShape,
        269 => LocalDiagnosticRoomSyncFailure::ConnectionFrameCanonical,
        270 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupSelfConnect,
        271 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupNoAddress,
        272 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupNoq,
        273 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupInternal,
        274 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupLocallyRejected,
        275 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupEndpointClosed,
        276 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupInvalidAlpn,
        277 => LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupOther,
        278 => LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderReset,
        279 => LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderConnectionLost,
        280 => LocalDiagnosticRoomSyncFailure::ProviderNoPath,
        281 => LocalDiagnosticRoomSyncFailure::AuthorityCrossAccountNoPath,
        282 => LocalDiagnosticRoomSyncFailure::AuthoritySameAccountNoPath,
        283 => LocalDiagnosticRoomSyncFailure::ProviderRouteUnavailable,
        284 => LocalDiagnosticRoomSyncFailure::ProviderRouteDeviceRevalidation,
        285 => LocalDiagnosticRoomSyncFailure::ProviderRouteInvalidAuthorityBinding,
        286 => LocalDiagnosticRoomSyncFailure::ProviderRouteExpired,
        287 => LocalDiagnosticRoomSyncFailure::ProviderRouteConflicted,
        288 => LocalDiagnosticRoomSyncFailure::ProviderRouteRevalidation,
        289 => LocalDiagnosticRoomSyncFailure::IncompletePostCommitAuthority,
        290 => LocalDiagnosticRoomSyncFailure::IncompleteCloseWrite,
        291 => LocalDiagnosticRoomSyncFailure::IncompleteRemoteClose,
        292 => LocalDiagnosticRoomSyncFailure::IncompleteCleanEof,
        293 => LocalDiagnosticRoomSyncFailure::SessionRetryWithoutClose,
        294 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityUnavailable,
        295 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStateUnavailable,
        296 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentUnavailable,
        297 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDurableMismatch,
        298 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStaleAccount,
        299 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRevisionChanged,
        300 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCommitGuard,
        301 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBindingLimit,
        302 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityInvalidLocalCommit,
        303 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityForwardTarget,
        304 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRecoveryOverlay,
        305 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBranding,
        306 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPostDurable,
        307 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCoreStore,
        308 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentStore,
        309 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityJoinedClosureStore,
        310 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityGovernanceStore,
        311 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityExistingRecoveryStore,
        312 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPeerSyncStore,
        313 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStore,
        314 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityEntropy,
        315 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPhysicalBlobPermit,
        316 => LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityAlreadyInstalled,
        317 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryInvalidInput,
        318 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingRoomCore,
        319 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRevisionExhausted,
        320 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRoomRevisionConflict,
        321 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentCasChanged,
        322 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryFinalCatalogMismatch,
        323 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityBindingMismatch,
        324 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAdmittedTargetMismatch,
        325 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStrictFreezeOpeningRequired,
        326 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDependencyMismatch,
        327 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStableReceiptMismatch,
        328 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryCommitIndeterminate,
        329 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentStore,
        330 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityStore,
        331 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRetentionStore,
        332 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAttachmentStore,
        333 => {
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySealedBundleDependencyMismatch
        }
        334 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMalformed,
        335 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMissing,
        336 => {
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointHashMismatch
        }
        337 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingChannelIndexDependency,
        338 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentPlacementMismatch,
        339 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentBaseLaneMismatch,
        340 => {
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedSegmentDependencyMissing
        }
        341 => LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStableReceiptMissing,
        _ => {
            return Err(LocalDiagnosticStoreError::Corrupt(
                "room-sync diagnostic failure is invalid",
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
        LocalDiagnosticProtocol::RoomLive => 10,
        LocalDiagnosticProtocol::RoomSync => 11,
        LocalDiagnosticProtocol::RoomBootstrap => 12,
        LocalDiagnosticProtocol::ContentProvider => 13,
        LocalDiagnosticProtocol::ByteStream => 14,
        LocalDiagnosticProtocol::LiveAudio => 15,
        LocalDiagnosticProtocol::AccountRecovery => 16,
        LocalDiagnosticProtocol::RoomSiblingBootstrap => 17,
        LocalDiagnosticProtocol::RoomTerminalGovernance => 18,
        LocalDiagnosticProtocol::RoomJoin => 19,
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
        10 => Ok(LocalDiagnosticProtocol::RoomLive),
        11 => Ok(LocalDiagnosticProtocol::RoomSync),
        12 => Ok(LocalDiagnosticProtocol::RoomBootstrap),
        13 => Ok(LocalDiagnosticProtocol::ContentProvider),
        14 => Ok(LocalDiagnosticProtocol::ByteStream),
        15 => Ok(LocalDiagnosticProtocol::LiveAudio),
        16 => Ok(LocalDiagnosticProtocol::AccountRecovery),
        17 => Ok(LocalDiagnosticProtocol::RoomSiblingBootstrap),
        18 => Ok(LocalDiagnosticProtocol::RoomTerminalGovernance),
        19 => Ok(LocalDiagnosticProtocol::RoomJoin),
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn room_sync_failure_round_trips_and_is_protocol_scoped() {
        let account_id = AccountId::from_bytes([7; 32]);
        let mut observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::RoomSync,
            outcome: LocalDiagnosticOutcome::RetryScheduled,
            room_sync_failure: Some(
                LocalDiagnosticRoomSyncFailure::SessionDocumentMissingDependencies,
            ),
            byte_count: 0,
            provider_detail: None,
            stream_detail: None,
        };
        let document_failures = [
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentMissingDependencies,
                LocalDiagnosticOutcome::RetryScheduled,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentRemoteHeadsMismatch,
                LocalDiagnosticOutcome::RetryScheduled,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentConcurrentChange,
                LocalDiagnosticOutcome::RetryScheduled,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentScope,
                LocalDiagnosticOutcome::Rejected,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentMalformed,
                LocalDiagnosticOutcome::Rejected,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentAuthority,
                LocalDiagnosticOutcome::AuthorityConflict,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentBudget,
                LocalDiagnosticOutcome::TimedOut,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentStore,
                LocalDiagnosticOutcome::Rejected,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentEngine,
                LocalDiagnosticOutcome::Rejected,
            ),
        ];
        for (offset, (failure, outcome)) in document_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            observation.outcome = outcome;
            let sequence = u64::try_from(offset + 1).unwrap();
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(156_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(account_id, &diagnostic_key(account_id, sequence), &encoded)
                    .unwrap()
                    .observation,
                observation
            );
        }
        let document_conflict_failures = [
            LocalDiagnosticRoomSyncFailure::SessionDocumentSessionSnapshotChanged,
            LocalDiagnosticRoomSyncFailure::SessionDocumentRegistryRevisionChanged,
            LocalDiagnosticRoomSyncFailure::SessionDocumentCommitRevisionConflict,
            LocalDiagnosticRoomSyncFailure::SessionDocumentPeerStateConflict,
            LocalDiagnosticRoomSyncFailure::SessionDocumentSegmentAlreadyAccepted,
            LocalDiagnosticRoomSyncFailure::SessionDocumentNoNewOperations,
            LocalDiagnosticRoomSyncFailure::SessionDocumentPendingRetentionConflict,
        ];
        observation.outcome = LocalDiagnosticOutcome::RetryScheduled;
        for (offset, failure) in document_conflict_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(221_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 120).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        observation.protocol = LocalDiagnosticProtocol::RoomSiblingBootstrap;
        let encoded = encode_record(9, observation, None);
        assert!(
            decode_record(account_id, &diagnostic_key(account_id, 140), &encoded).is_err(),
            "RoomSync document subtype must be rejected for sibling protocol"
        );
        observation.protocol = LocalDiagnosticProtocol::RoomSync;

        let provider_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingProviderCurrentAuthorityChanged,
            LocalDiagnosticRoomSyncFailure::SiblingProviderPeerAuthorityInvalid,
            LocalDiagnosticRoomSyncFailure::SiblingProviderManifest,
            LocalDiagnosticRoomSyncFailure::SiblingProviderRoomAuthority,
            LocalDiagnosticRoomSyncFailure::SiblingProviderRoomReference,
            LocalDiagnosticRoomSyncFailure::SiblingProviderShape,
            LocalDiagnosticRoomSyncFailure::SiblingProviderCrypto,
            LocalDiagnosticRoomSyncFailure::SiblingProviderEntropy,
            LocalDiagnosticRoomSyncFailure::SiblingProviderClock,
            LocalDiagnosticRoomSyncFailure::SiblingProviderNonce,
            LocalDiagnosticRoomSyncFailure::SiblingProviderRecoveryPlan,
            LocalDiagnosticRoomSyncFailure::SiblingProviderPreparedStateChanged,
            LocalDiagnosticRoomSyncFailure::SiblingProviderIntentUnavailable,
            LocalDiagnosticRoomSyncFailure::SiblingProviderAccountViewUnavailable,
            LocalDiagnosticRoomSyncFailure::SiblingProviderInvalidAccountView,
            LocalDiagnosticRoomSyncFailure::SiblingProviderInvalidPrepared,
            LocalDiagnosticRoomSyncFailure::SiblingProviderStore,
        ];
        observation.protocol = LocalDiagnosticProtocol::RoomSiblingBootstrap;
        observation.outcome = LocalDiagnosticOutcome::Rejected;
        for (offset, failure) in provider_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(165_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 30).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        let frame_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverHelloWrite,
            LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverAuthorityPagesWrite,
            LocalDiagnosticRoomSyncFailure::SiblingFrameProviderHelloRead,
            LocalDiagnosticRoomSyncFailure::SiblingFrameProviderAuthorityPagesRead,
            LocalDiagnosticRoomSyncFailure::SiblingFrameProviderProofRead,
            LocalDiagnosticRoomSyncFailure::SiblingFrameReceiverProofWrite,
            LocalDiagnosticRoomSyncFailure::SiblingFrameReadyRead,
        ];
        for (offset, failure) in frame_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(182_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 50).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        let ready_and_driver_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadTimeout,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadHeader,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadBody,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadUnexpectedMessageType,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadResource,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadMalformedFrame,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadCanonical,
            LocalDiagnosticRoomSyncFailure::SiblingReadyReadUnexpectedWrite,
            LocalDiagnosticRoomSyncFailure::SiblingProviderDriver,
        ];
        for (offset, failure) in ready_and_driver_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(189_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 70).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        let driver_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidBudget,
            LocalDiagnosticRoomSyncFailure::SiblingDriverLocalIdentityUnavailable,
            LocalDiagnosticRoomSyncFailure::SiblingDriverSnapshotChanged,
            LocalDiagnosticRoomSyncFailure::SiblingDriverDocumentLimit,
            LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorityRecordLimit,
            LocalDiagnosticRoomSyncFailure::SiblingDriverMissingProviderMessage,
            LocalDiagnosticRoomSyncFailure::SiblingDriverUnexpectedRecord,
            LocalDiagnosticRoomSyncFailure::SiblingDriverHeadMismatch,
            LocalDiagnosticRoomSyncFailure::SiblingDriverInstalledMismatch,
            LocalDiagnosticRoomSyncFailure::SiblingDriverChangeBudgetExceeded,
            LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidAutomergeMessage,
            LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidRetention,
            LocalDiagnosticRoomSyncFailure::SiblingDriverInvalidMetadataReceipt,
            LocalDiagnosticRoomSyncFailure::SiblingDriverBootstrap,
            LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorization,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIo,
            LocalDiagnosticRoomSyncFailure::SiblingDriverCanonical,
            LocalDiagnosticRoomSyncFailure::SiblingDriverRecord,
            LocalDiagnosticRoomSyncFailure::SiblingDriverShape,
            LocalDiagnosticRoomSyncFailure::SiblingDriverLimit,
            LocalDiagnosticRoomSyncFailure::SiblingDriverDocument,
            LocalDiagnosticRoomSyncFailure::SiblingDriverAuthorityTransfer,
            LocalDiagnosticRoomSyncFailure::SiblingDriverStore,
        ];
        for (offset, failure) in driver_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(198_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 90).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        let sibling_io_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoAuthority,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoTerminal,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoInvalidSession,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoInstalledBindingMismatch,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoNotComplete,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoSequenceExhausted,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoRecord,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoFlow,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoFrame,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoStream,
            LocalDiagnosticRoomSyncFailure::SiblingDriverIoResource,
        ];
        for (offset, failure) in sibling_io_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(228_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 160).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        observation.protocol = LocalDiagnosticProtocol::RoomSync;
        let encoded = encode_record(9, observation, None);
        assert!(
            decode_record(account_id, &diagnostic_key(account_id, 180), &encoded).is_err(),
            "sibling IO subtype must be rejected for RoomSync protocol"
        );
        observation.protocol = LocalDiagnosticProtocol::RoomSiblingBootstrap;
        let sibling_flow_failures = [
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowSessionState,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowScope,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowInventory,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowMetadataOrder,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowRetentionOrder,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowUnexpected,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowLimit,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowSequence,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowRecord,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowFrame,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowStream,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowAuthorityTransfer,
            LocalDiagnosticRoomSyncFailure::SiblingDriverFlowResource,
        ];
        for (offset, failure) in sibling_flow_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(239_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 190).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        observation.protocol = LocalDiagnosticProtocol::RoomSync;
        let encoded = encode_record(9, observation, None);
        assert!(
            decode_record(account_id, &diagnostic_key(account_id, 210), &encoded).is_err(),
            "sibling flow subtype must be rejected for RoomSync protocol"
        );
        let connection_failures = [
            LocalDiagnosticRoomSyncFailure::ConnectionConnectResource,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectTimeout,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohSetup,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohConnecting,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohConnection,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectIrohOther,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameReadTimeout,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteTimeout,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderEarly,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderTransport,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameBodyEarly,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameBodyTransport,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteStopped,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameWriteConnectionLost,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameUnexpectedMessageType,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameResource,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameShape,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameCanonical,
        ];
        for (offset, failure) in connection_failures.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(252_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 220).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        let connection_refinements = [
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupSelfConnect,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupNoAddress,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupNoq,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupInternal,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupLocallyRejected,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupEndpointClosed,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupInvalidAlpn,
            LocalDiagnosticRoomSyncFailure::ConnectionConnectSetupOther,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderReset,
            LocalDiagnosticRoomSyncFailure::ConnectionFrameHeaderConnectionLost,
            LocalDiagnosticRoomSyncFailure::ProviderNoPath,
            LocalDiagnosticRoomSyncFailure::AuthorityCrossAccountNoPath,
            LocalDiagnosticRoomSyncFailure::AuthoritySameAccountNoPath,
        ];
        for (offset, failure) in connection_refinements.into_iter().enumerate() {
            observation.room_sync_failure = Some(failure);
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &(270_u16 + offset as u16).to_be_bytes());
            assert_eq!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 240).unwrap()),
                    &encoded,
                )
                .unwrap()
                .observation,
                observation
            );
        }
        observation.protocol = LocalDiagnosticProtocol::RoomSiblingBootstrap;
        let encoded = encode_record(9, observation, None);
        assert!(
            decode_record(account_id, &diagnostic_key(account_id, 250), &encoded).is_err(),
            "RoomSync connection subtype must be rejected for sibling protocol"
        );
        observation.protocol = LocalDiagnosticProtocol::RoomSync;

        for failure in [
            LocalDiagnosticRoomSyncFailure::SessionScheduledAuthorityChanged,
            LocalDiagnosticRoomSyncFailure::SessionScheduledLeaseChanged,
            LocalDiagnosticRoomSyncFailure::SessionNetwork,
            LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleAccountAuthority,
            LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleRoomAuthority,
            LocalDiagnosticRoomSyncFailure::ProviderRouteUnavailable,
            LocalDiagnosticRoomSyncFailure::ProviderRouteDeviceRevalidation,
            LocalDiagnosticRoomSyncFailure::ProviderRouteInvalidAuthorityBinding,
            LocalDiagnosticRoomSyncFailure::ProviderRouteExpired,
            LocalDiagnosticRoomSyncFailure::ProviderRouteConflicted,
            LocalDiagnosticRoomSyncFailure::ProviderRouteRevalidation,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStateUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDurableMismatch,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStaleAccount,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRevisionChanged,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCommitGuard,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBindingLimit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityInvalidLocalCommit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityForwardTarget,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRecoveryOverlay,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBranding,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPostDurable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCoreStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityJoinedClosureStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityGovernanceStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityExistingRecoveryStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPeerSyncStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityEntropy,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPhysicalBlobPermit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityAlreadyInstalled,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryInvalidInput,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingRoomCore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRevisionExhausted,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRoomRevisionConflict,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentCasChanged,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryFinalCatalogMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityBindingMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAdmittedTargetMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStrictFreezeOpeningRequired,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDependencyMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStableReceiptMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryCommitIndeterminate,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRetentionStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAttachmentStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySealedBundleDependencyMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMalformed,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMissing,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointHashMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingChannelIndexDependency,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentPlacementMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentBaseLaneMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedSegmentDependencyMissing,
        ] {
            observation.room_sync_failure = Some(failure);
            observation.outcome = if matches!(
                failure,
                LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleAccountAuthority
                    | LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleRoomAuthority
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteUnavailable
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteDeviceRevalidation
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteInvalidAuthorityBinding
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteExpired
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteConflicted
                    | LocalDiagnosticRoomSyncFailure::ProviderRouteRevalidation
            ) {
                LocalDiagnosticOutcome::AuthorityConflict
            } else {
                LocalDiagnosticOutcome::Rejected
            };
            let encoded = encode_record(9, observation, None);
            assert_eq!(&encoded[14..16], &failure.code().to_be_bytes());
            assert_eq!(
                decode_record(account_id, &diagnostic_key(account_id, 10), &encoded)
                    .unwrap()
                    .observation,
                observation
            );
        }

        observation.room_sync_failure =
            Some(LocalDiagnosticRoomSyncFailure::SessionIoNetworkTerminalScopeViolation);
        let encoded = encode_record(10, observation, None);
        assert_eq!(&encoded[14..16], &112_u16.to_be_bytes());
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 2), &encoded)
                .unwrap()
                .observation,
            observation
        );

        observation.room_sync_failure = Some(LocalDiagnosticRoomSyncFailure::ConnectionProtocol);
        observation.outcome = LocalDiagnosticOutcome::Rejected;
        let encoded = encode_record(11, observation, None);
        assert_eq!(&encoded[14..16], &8_u16.to_be_bytes());
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 3), &encoded)
                .unwrap()
                .observation,
            observation
        );

        observation.protocol = LocalDiagnosticProtocol::FriendPacket;
        assert!(matches!(
            validate_observation(observation),
            Err(LocalDiagnosticStoreError::InvalidObservation)
        ));

        observation.protocol = LocalDiagnosticProtocol::RoomSiblingBootstrap;
        observation.room_sync_failure =
            Some(LocalDiagnosticRoomSyncFailure::SiblingEstablishConnect);
        let encoded = encode_record(12, observation, None);
        assert_eq!(&encoded[14..16], &122_u16.to_be_bytes());
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 4), &encoded)
                .unwrap()
                .observation,
            observation
        );

        observation.room_sync_failure =
            Some(LocalDiagnosticRoomSyncFailure::SiblingEstablishServiceVerifyProvider);
        let encoded = encode_record(13, observation, None);
        assert_eq!(&encoded[14..16], &152_u16.to_be_bytes());
        assert_eq!(
            decode_record(account_id, &diagnostic_key(account_id, 5), &encoded)
                .unwrap()
                .observation,
            observation
        );

        observation.room_sync_failure =
            Some(LocalDiagnosticRoomSyncFailure::SessionDocumentMissingDependencies);
        observation.outcome = LocalDiagnosticOutcome::RetryScheduled;
        let encoded = encode_record(14, observation, None);
        assert_eq!(&encoded[14..16], &156_u16.to_be_bytes());
        assert!(matches!(
            decode_record(account_id, &diagnostic_key(account_id, 6), &encoded),
            Err(LocalDiagnosticStoreError::Corrupt(
                "diagnostic provider detail is invalid"
            ))
        ));

        observation.room_sync_failure = Some(LocalDiagnosticRoomSyncFailure::ConnectionTransport);
        assert!(matches!(
            validate_observation(observation),
            Err(LocalDiagnosticStoreError::InvalidObservation)
        ));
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
    fn refined_room_sync_failures_persist_across_reopen() {
        let account_id = AccountId::from_bytes([10; 32]);
        let failures = [
            LocalDiagnosticRoomSyncFailure::SessionScheduledAuthorityChanged,
            LocalDiagnosticRoomSyncFailure::SessionScheduledLeaseChanged,
            LocalDiagnosticRoomSyncFailure::SessionNetwork,
            LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleAccountAuthority,
            LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleRoomAuthority,
            LocalDiagnosticRoomSyncFailure::ProviderRouteUnavailable,
            LocalDiagnosticRoomSyncFailure::ProviderRouteDeviceRevalidation,
            LocalDiagnosticRoomSyncFailure::ProviderRouteInvalidAuthorityBinding,
            LocalDiagnosticRoomSyncFailure::ProviderRouteExpired,
            LocalDiagnosticRoomSyncFailure::ProviderRouteConflicted,
            LocalDiagnosticRoomSyncFailure::ProviderRouteRevalidation,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStateUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentUnavailable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDurableMismatch,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStaleAccount,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRevisionChanged,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCommitGuard,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBindingLimit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityInvalidLocalCommit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityForwardTarget,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityRecoveryOverlay,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityBranding,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPostDurable,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityCoreStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityDocumentStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityJoinedClosureStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityGovernanceStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityExistingRecoveryStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPeerSyncStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityStore,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityEntropy,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityPhysicalBlobPermit,
            LocalDiagnosticRoomSyncFailure::SessionRoomAuthorityAlreadyInstalled,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryInvalidInput,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingRoomCore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRevisionExhausted,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRoomRevisionConflict,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentCasChanged,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryFinalCatalogMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityBindingMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAdmittedTargetMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStrictFreezeOpeningRequired,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDependencyMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryStableReceiptMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryCommitIndeterminate,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryDocumentStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAuthorityStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryRetentionStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryAttachmentStore,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySealedBundleDependencyMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMalformed,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointMissing,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedCheckpointHashMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoveryMissingChannelIndexDependency,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentPlacementMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySegmentBaseLaneMismatch,
            LocalDiagnosticRoomSyncFailure::SessionExistingRecoverySelectedSegmentDependencyMissing,
        ];
        assert_eq!(
            failures.map(LocalDiagnosticRoomSyncFailure::code),
            [
                33, 34, 114, 115, 116, 283, 284, 285, 286, 287, 288, 294, 295, 296, 297, 298, 299,
                300, 301, 302, 303, 304, 305, 306, 307, 308, 309, 310, 311, 312, 313, 314, 315,
                316, 317, 318, 319, 320, 321, 322, 323, 324, 325, 326, 327, 328, 329, 330, 331,
                332, 333, 334, 335, 336, 337, 338, 339, 340,
            ]
        );

        for chunk in failures.as_slice().chunks(MAX_RECENT_LOCAL_DIAGNOSTICS) {
            let temp = tempfile::tempdir().unwrap();
            {
                let store = Store::open(Some(temp.path())).unwrap();
                for (offset, failure) in chunk.iter().copied().enumerate() {
                    let outcome = if matches!(
                        failure,
                        LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleAccountAuthority
                            | LocalDiagnosticRoomSyncFailure::ConnectionPeerStaleRoomAuthority
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteUnavailable
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteDeviceRevalidation
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteInvalidAuthorityBinding
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteExpired
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteConflicted
                            | LocalDiagnosticRoomSyncFailure::ProviderRouteRevalidation
                    ) {
                        LocalDiagnosticOutcome::AuthorityConflict
                    } else {
                        LocalDiagnosticOutcome::Rejected
                    };
                    store
                        .local_diagnostics()
                        .append(
                            account_id,
                            u64::try_from(offset + 1).unwrap(),
                            LocalDiagnosticObservation {
                                direction: LocalDiagnosticDirection::Outbound,
                                protocol: LocalDiagnosticProtocol::RoomSync,
                                outcome,
                                room_sync_failure: Some(failure),
                                byte_count: 0,
                                provider_detail: None,
                                stream_detail: None,
                            },
                        )
                        .unwrap();
                }
            }
            let reopened = Store::open(Some(temp.path())).unwrap();
            let mut persisted = reopened
                .local_diagnostics()
                .recent(account_id, chunk.len())
                .unwrap()
                .into_iter()
                .map(|record| record.observation.room_sync_failure.unwrap().code())
                .collect::<Vec<_>>();
            persisted.sort_unstable();
            assert_eq!(
                persisted,
                chunk
                    .iter()
                    .copied()
                    .map(LocalDiagnosticRoomSyncFailure::code)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn document_failure_outcome_pairs_are_fail_closed_on_append_and_decode() {
        let account_id = AccountId::from_bytes([8; 32]);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let invalid_pairs = [
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentMissingDependencies,
                LocalDiagnosticOutcome::Rejected,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentScope,
                LocalDiagnosticOutcome::RetryScheduled,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentAuthority,
                LocalDiagnosticOutcome::Rejected,
            ),
            (
                LocalDiagnosticRoomSyncFailure::SessionDocumentBudget,
                LocalDiagnosticOutcome::AuthorityConflict,
            ),
        ];

        for (offset, (failure, outcome)) in invalid_pairs.into_iter().enumerate() {
            let observation = LocalDiagnosticObservation {
                direction: LocalDiagnosticDirection::Outbound,
                protocol: LocalDiagnosticProtocol::RoomSync,
                outcome,
                room_sync_failure: Some(failure),
                byte_count: 0,
                provider_detail: None,
                stream_detail: None,
            };
            assert!(matches!(
                store.local_diagnostics().append(
                    account_id,
                    u64::try_from(offset + 1).unwrap(),
                    observation,
                ),
                Err(LocalDiagnosticStoreError::InvalidObservation)
            ));

            let encoded = encode_record(9, observation, None);
            assert!(matches!(
                decode_record(
                    account_id,
                    &diagnostic_key(account_id, u64::try_from(offset + 1).unwrap()),
                    &encoded,
                ),
                Err(LocalDiagnosticStoreError::Corrupt(
                    "diagnostic provider detail is invalid"
                ))
            ));
        }
        assert!(
            store
                .local_diagnostics()
                .recent(account_id, 1)
                .unwrap()
                .is_empty()
        );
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

    #[test]
    fn extended_protocol_tags_are_stable() {
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomLive), 10);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomSync), 11);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomBootstrap), 12);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::ContentProvider), 13);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::ByteStream), 14);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::LiveAudio), 15);
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::AccountRecovery), 16);
        assert_eq!(
            protocol_tag(LocalDiagnosticProtocol::RoomSiblingBootstrap),
            17
        );
        assert_eq!(
            protocol_tag(LocalDiagnosticProtocol::RoomTerminalGovernance),
            18
        );
        assert_eq!(protocol_tag(LocalDiagnosticProtocol::RoomJoin), 19);
        assert_eq!(
            decode_protocol(10).unwrap(),
            LocalDiagnosticProtocol::RoomLive
        );
        assert_eq!(
            decode_protocol(11).unwrap(),
            LocalDiagnosticProtocol::RoomSync
        );
        assert_eq!(
            decode_protocol(12).unwrap(),
            LocalDiagnosticProtocol::RoomBootstrap
        );
        assert_eq!(
            decode_protocol(13).unwrap(),
            LocalDiagnosticProtocol::ContentProvider
        );
        assert_eq!(
            decode_protocol(14).unwrap(),
            LocalDiagnosticProtocol::ByteStream
        );
        assert_eq!(
            decode_protocol(15).unwrap(),
            LocalDiagnosticProtocol::LiveAudio
        );
        assert_eq!(
            decode_protocol(16).unwrap(),
            LocalDiagnosticProtocol::AccountRecovery
        );
        assert_eq!(
            decode_protocol(17).unwrap(),
            LocalDiagnosticProtocol::RoomSiblingBootstrap
        );
        assert_eq!(
            decode_protocol(18).unwrap(),
            LocalDiagnosticProtocol::RoomTerminalGovernance
        );
        assert_eq!(
            decode_protocol(19).unwrap(),
            LocalDiagnosticProtocol::RoomJoin
        );
    }
}
