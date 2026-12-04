//! Message-type registry for Hub wire frames. The header code is open: a code this build does
//! not know reads as unknown (`FrameError::UnknownMessageType`), never as a malformed frame. A
//! reserved code, a retired message type, is refused as invalid (`FrameError::ReservedMessageType`)
//! and never reused.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Validated numeric message type carried in the fixed frame header.
///
/// Every discriminant is explicit and serialization delegates to [`Self::code`],
/// so Rust variant order is not a wire contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum MessageType {
    RootGovernance = 0x0001,
    DeviceOperation = 0x0002,
    DeviceRoute = 0x0003,
    DeviceManifest = 0x0004,
    HubCard = 0x0005,
    FriendRequest = 0x0006,
    FriendDecision = 0x0007,
    Packet = 0x0008,
    Receipt = 0x0009,
    DeviceSync = 0x000a,
    Pairing = 0x000b,
    DeviceCatalog = 0x000d,
    PeerGovernance = 0x000e,
    ManifestRefresh = 0x000f,
    Room = 0x0010,
    RoomSync = 0x0013,
    Content = 0x0015,
    LiveAudio = 0x0017,
    ManifestAuthority = 0x0019,
    AccountRecovery = 0x001a,
    ArtifactAuthority = 0x0020,
    RoomJoin = 0x001f,
    RoomScoped = 0x0021,
    DmHistoryHello = 0x0022,
    DmHistoryWant = 0x0023,
    DmHistoryPage = 0x0024,
    ProfilePhotoRequest = 0x0025,
    ProfilePhotoResponse = 0x0026,
    DmTyping = 0x0027,
    BackupBuddyRequest = 0x0028,
    BackupBuddyResponse = 0x0029,
    BackupFileChunk = 0x002a,
    /// Bounded mailbox operation envelope.
    MailboxFrame = 0x002b,
    /// Root-authorized friend-assisted history; separate from mailbox custody.
    FriendRecoveryFrame = 0x002c,
    /// #182: one frame of an approved DM-history share transfer.
    DmHistoryShare = 0x002d,
    /// Note 33, S7: one mini app realtime frame on a live DM connection.
    DmAppRealtime = 0x002e,
    /// Stickers: a request for one public sticker pack item by its hash.
    StickerPackRequest = 0x002f,
    /// Stickers: the item a holder serves, or none.
    StickerPackResponse = 0x0030,
    /// Ephemeral, opt-in direct-message poke on a live friend connection.
    DmPoke = 0x0031,
    /// Bots: the read-only card a person sees before adding a bot.
    BotAddPreviewRequest = 0x0032,
    /// Bots: that card.
    BotAddPreviewResponse = 0x0033,
    /// Bots: one signed request to add a bot to a Space or group.
    BotAddRequest = 0x0034,
    /// Bots: the bot's closed-set answer.
    BotAddResponse = 0x0035,
    /// Link previews: one url asked of a mailbox host's preview service.
    LinkPreviewRequest = 0x0036,
    /// Link previews: the service's answer.
    LinkPreviewResponse = 0x0037,
}

impl MessageType {
    /// The retired message types' codes, which no frame carries and no type takes again: the
    /// legacy room session, live, bootstrap, sibling session and bootstrap and terminal governance
    /// protocols, the Space blob preflight, and the dormant byte stream.
    pub const RESERVED_CODES: &'static [u16] = &[
        0x000c, 0x0011, 0x0012, 0x0014, 0x0016, 0x0018, 0x001b, 0x001c, 0x001d, 0x001e,
    ];

    /// The message types that live only as a label inside signature and AAD transcripts: their
    /// code is signed and must not change, but no frame of the type is written or read.
    pub const TRANSCRIPT_ONLY_CODES: &'static [u16] = &[0x0010, 0x0013, 0x0015, 0x001f];

    /// Whether `code` is a retired message type's.
    #[must_use]
    pub const fn is_reserved(code: u16) -> bool {
        crate::wire::reserved_contains(Self::RESERVED_CODES, code)
    }

    /// Whether `code` is a transcript-only label that no frame may carry.
    #[must_use]
    pub const fn is_transcript_only(code: u16) -> bool {
        crate::wire::reserved_contains(Self::TRANSCRIPT_ONLY_CODES, code)
    }

    /// Returns the registered type for a raw header code.
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            0x0001 => Some(Self::RootGovernance),
            0x0002 => Some(Self::DeviceOperation),
            0x0003 => Some(Self::DeviceRoute),
            0x0004 => Some(Self::DeviceManifest),
            0x0005 => Some(Self::HubCard),
            0x0006 => Some(Self::FriendRequest),
            0x0007 => Some(Self::FriendDecision),
            0x0008 => Some(Self::Packet),
            0x0009 => Some(Self::Receipt),
            0x000a => Some(Self::DeviceSync),
            0x000b => Some(Self::Pairing),
            0x000d => Some(Self::DeviceCatalog),
            0x000e => Some(Self::PeerGovernance),
            0x000f => Some(Self::ManifestRefresh),
            0x0010 => Some(Self::Room),
            0x0013 => Some(Self::RoomSync),
            0x0015 => Some(Self::Content),
            0x0017 => Some(Self::LiveAudio),
            0x0019 => Some(Self::ManifestAuthority),
            0x001a => Some(Self::AccountRecovery),
            0x0020 => Some(Self::ArtifactAuthority),
            0x001f => Some(Self::RoomJoin),
            0x0021 => Some(Self::RoomScoped),
            0x0022 => Some(Self::DmHistoryHello),
            0x0023 => Some(Self::DmHistoryWant),
            0x0024 => Some(Self::DmHistoryPage),
            0x0025 => Some(Self::ProfilePhotoRequest),
            0x0026 => Some(Self::ProfilePhotoResponse),
            0x0027 => Some(Self::DmTyping),
            0x0028 => Some(Self::BackupBuddyRequest),
            0x0029 => Some(Self::BackupBuddyResponse),
            0x002a => Some(Self::BackupFileChunk),
            0x002b => Some(Self::MailboxFrame),
            0x002c => Some(Self::FriendRecoveryFrame),
            0x002d => Some(Self::DmHistoryShare),
            0x002e => Some(Self::DmAppRealtime),
            0x002f => Some(Self::StickerPackRequest),
            0x0030 => Some(Self::StickerPackResponse),
            0x0031 => Some(Self::DmPoke),
            0x0032 => Some(Self::BotAddPreviewRequest),
            0x0033 => Some(Self::BotAddPreviewResponse),
            0x0034 => Some(Self::BotAddRequest),
            0x0035 => Some(Self::BotAddResponse),
            0x0036 => Some(Self::LinkPreviewRequest),
            0x0037 => Some(Self::LinkPreviewResponse),
            _ => None,
        }
    }

    /// Returns the explicit wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }
}

const _: () = {
    let mut index = 0;
    while index < MessageType::RESERVED_CODES.len() {
        assert!(
            MessageType::from_code(MessageType::RESERVED_CODES[index]).is_none(),
            "a reserved message type code is reused"
        );
        index += 1;
    }
    index = 0;
    while index < MessageType::TRANSCRIPT_ONLY_CODES.len() {
        let code = MessageType::TRANSCRIPT_ONLY_CODES[index];
        assert!(
            MessageType::from_code(code).is_some(),
            "a transcript-only message type code is not registered"
        );
        assert!(
            !MessageType::is_reserved(code),
            "a transcript-only message type code is also reserved"
        );
        index += 1;
    }
};

impl Serialize for MessageType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.code())
    }
}

impl<'de> Deserialize<'de> for MessageType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        Self::from_code(code).ok_or_else(|| de::Error::custom("unknown Hub message type"))
    }
}
