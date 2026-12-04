//! Plan slice S44a (ADR 0055 owner decision 77): the device-signed presence
//! state one device announces to the other members of a Space -- online
//! presence, not voice.
//!
//! Presence is ephemeral on the wire. A [`SignedPresenceState`] travels only
//! in `RoomScopedFrameKind::PresenceState` frames on its Space's governance
//! topic, to peers that read that topic, and never enters the operation log,
//! the outbox or a mailbox; a receiver may keep an account's newest one as
//! last-seen evidence (owner decision 79). A device draws a fresh random
//! [`PresenceIncarnation`] each time its network starts and numbers the
//! states of that incarnation from 1, strictly increasing; it repeats its
//! current state as a heartbeat, and a state with [`PresenceFlags::OFFLINE`]
//! ends its presence.
//!
//! A receiver keeps or forwards a state only after checking its device
//! signature (`hub_crypto::verify_presence_state_signature`) against the
//! author's current manifest, the author's current membership,
//! [`PresenceStateUnsigned::is_fresh_at`] and
//! [`PresenceStateUnsigned::supersedes`] against the state it already holds.
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, the author's authority or membership, or its freshness.
//!
//! P-PRESENCE-SCALE D1: a state ends in an extension region
//! ([`PresenceStateExt`]) that says how often its device renews it, which
//! grows with the Space's size ([`presence_renewal_ms`]). A receiver expires a
//! state two and a half renewals after its creation, clamped to its receipt
//! ([`PresenceStateUnsigned::expiry_ms`]), and takes it as fresh for that
//! long plus the allowed clock skew ([`PresenceStateUnsigned::max_age_ms`]).
//! A state travels on its Space's presence gossip tree named by its
//! [`derive_presence_gossip_id`].

use std::ops::BitOr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::BoundedString,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion,
        encode_canonical_body, extensions, private,
    },
    ids::{AccountId, DeviceId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, MAX_EXTENSION_ENTRIES, PRESENCE_ACTIVITY_LABEL_BYTES,
        PRESENCE_RENEWAL_MAX_MS, PRESENCE_RENEWAL_MEMBERS, PRESENCE_RENEWAL_MIN_MS,
        PRESENCE_STATE_EXTENSION_BYTES, PRESENCE_STATE_UNSIGNED_BYTES, SIGNED_PRESENCE_STATE_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// The BLAKE3 derive-key context of a presence state's gossip id.
const PRESENCE_GOSSIP_ID_CONTEXT: &str = "hub.presence-gossip-id.v1";

/// P-PRESENCE-SCALE D1: the interval at which a device renews its presence
/// state in a Space of `members` members: [`PRESENCE_RENEWAL_MIN_MS`] up to
/// [`PRESENCE_RENEWAL_MEMBERS`] members, then in proportion to the members,
/// at most [`PRESENCE_RENEWAL_MAX_MS`].
#[must_use]
pub fn presence_renewal_ms(members: usize) -> u64 {
    let members = u64::try_from(members).unwrap_or(u64::MAX);
    (PRESENCE_RENEWAL_MIN_MS.saturating_mul(members) / PRESENCE_RENEWAL_MEMBERS)
        .clamp(PRESENCE_RENEWAL_MIN_MS, PRESENCE_RENEWAL_MAX_MS)
}

/// P-PRESENCE-SCALE D1: the id a state carries on its Space's presence gossip
/// tree, in place of an operation id: the BLAKE3 derive-key hash of the
/// canonical signed state. Two devices name one state alike, and two states
/// never share an id.
pub fn derive_presence_gossip_id(
    state: &SignedPresenceState,
) -> Result<RoomOperationId, CanonicalWireError> {
    Ok(RoomOperationId::from_bytes(blake3::derive_key(
        PRESENCE_GOSSIP_ID_CONTEXT,
        &encode_canonical_body(state)?,
    )))
}

/// A random 16-byte presence incarnation: one device's one network run, from
/// its start to its stop or expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresenceIncarnation([u8; 16]);

impl PresenceIncarnation {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// A presence state's closed flag set, one byte on the wire; a byte with any
/// other bit set does not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PresenceFlags(u8);

impl PresenceFlags {
    pub const NONE: Self = Self(0);
    /// The device goes offline cleanly; this state ends its presence.
    pub const OFFLINE: Self = Self(1);
    /// The device turned status sharing off: receivers erase its account's
    /// last seen. Only valid together with [`Self::OFFLINE`].
    pub const HIDDEN: Self = Self(1 << 1);
    const KNOWN_BITS: u8 = Self::OFFLINE.0 | Self::HIDDEN.0;

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Result<Self, PresenceStateShapeError> {
        if bits & !Self::KNOWN_BITS != 0 {
            return Err(PresenceStateShapeError::UnknownFlags);
        }
        Ok(Self(bits))
    }

    /// Whether every flag of `flags` is set here.
    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}

impl BitOr for PresenceFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Serialize for PresenceFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for PresenceFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// Activity status (2026-11-30): what a member is doing, carried inside a
/// presence state's extension region. The label is the matched display name
/// only -- never a process path, command line or raw process list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceActivity {
    /// 0 playing, 1 listening, 2 using (an app). Other values are kept and
    /// read as the generic "using" form, so a later kind stays displayable.
    pub kind: u8,
    /// [`PRESENCE_ACTIVITY_LABEL_BYTES`] at most.
    pub label: BoundedString<PRESENCE_ACTIVITY_LABEL_BYTES>,
    /// The sender's wall clock when the activity started, when it knows.
    pub started_at_ms: Option<u64>,
}

/// Whether `character` is a Unicode format (Cf), bidi-control, zero-width or
/// line/paragraph separator character: these are never part of a display
/// name and can hide or reorder what people read. A zero-width joiner and the
/// emoji presentation selector are judged in context instead
/// ([`forbidden_activity_label_char_at`]).
fn forbidden_activity_label_char(character: char) -> bool {
    matches!(
        character as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    ) || character.is_control()
        || matches!(character, '\u{2028}' | '\u{2029}')
}

/// Characters that render as nothing (Hangul and Braille fillers and the
/// like): a label of only these and whitespace is empty, and a sender drops
/// them.
fn invisible_filler_char(character: char) -> bool {
    matches!(
        character as u32,
        0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x2800 | 0x3164 | 0xFFA0 | 0x034F
    )
}

/// Whether `character` is an emoji a joiner or presentation selector may
/// follow: the pictographic and symbol blocks emoji sequences are built from.
fn emoji_base_char(character: char) -> bool {
    matches!(
        character as u32,
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21AA
            | 0x2300..=0x23FF
            | 0x24C2
            | 0x25A0..=0x27BF
            | 0x2934..=0x2935
            | 0x2B00..=0x2BFF
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

/// [`forbidden_activity_label_char`] for the character at `index` of
/// `characters`, except that a zero-width joiner between two emoji and an
/// emoji presentation selector (U+FE0F) after an emoji or a keycap base stay:
/// they are part of the emoji people see, not hidden text.
fn forbidden_activity_label_char_at(characters: &[char], index: usize) -> bool {
    let character = characters[index];
    let previous = index.checked_sub(1).map(|at| characters[at]);
    let next = characters.get(index + 1).copied();
    match character {
        '\u{FE0F}' => !previous.is_some_and(|previous| {
            emoji_base_char(previous) || matches!(previous, '0'..='9' | '#' | '*')
        }),
        '\u{200D}' => {
            !(previous.is_some_and(|previous| emoji_base_char(previous) || previous == '\u{FE0F}')
                && next.is_some_and(emoji_base_char))
        }
        character => forbidden_activity_label_char(character),
    }
}

/// Whether a label token can name a place or a private thing rather than a
/// title: a URL (`scheme://`, `www.`), a bare domain (`example.com`), an IP
/// address with or without a port or path, or a Windows or Unix file path.
/// Never shared, because a media or window title may carry one.
fn activity_label_token_is_private(token: &str) -> bool {
    let folded = token.to_lowercase();
    if folded.contains("://") || folded.contains("www.") {
        return true;
    }
    let trimmed = token.trim_matches(|character: char| {
        matches!(
            character,
            '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | ',' | ';' | '!' | '?'
        )
    });
    // File paths: a drive (`C:\`, `C:/`), a UNC or any backslash path, or a
    // Unix absolute, home or relative path.
    let bytes = trimmed.as_bytes();
    if trimmed.contains('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
        || trimmed.starts_with('/')
        || trimmed.starts_with("~/")
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
    {
        return true;
    }
    let host = trimmed
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(['.', ':']);
    // An IPv6 address: brackets, or a `::` or three colons between hex
    // digits (a "1:02:33" running time stays).
    if host.starts_with('[')
        || ((host.contains("::") || host.matches(':').count() >= 3)
            && host
                .chars()
                .all(|character| character.is_ascii_hexdigit() || character == ':'))
    {
        return true;
    }
    let host = host.split(':').next().unwrap_or_default();
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|label| label.is_empty()) {
        return false;
    }
    // An IPv4 address.
    if labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok()) {
        return true;
    }
    // A bare domain: name labels of letters, digits and hyphens and a
    // lower-case top-level label of letters only ("Mr.Robot" stays).
    let top = labels[labels.len() - 1];
    (2..=24).contains(&top.len())
        && top.chars().all(|character| character.is_ascii_lowercase())
        && labels[..labels.len() - 1].iter().all(|label| {
            label
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-')
        })
}

fn truncate_activity_label(label: &str) -> String {
    if label.len() <= PRESENCE_ACTIVITY_LABEL_BYTES {
        return label.to_owned();
    }
    let mut end = PRESENCE_ACTIVITY_LABEL_BYTES;
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    label[..end].trim_end().to_owned()
}

/// A display name with no format/bidi/zero-width characters (emoji
/// sequences kept), no invisible fillers and no private tokens (URLs,
/// domains, IP addresses, file paths), its whitespace folded, truncated to
/// the label bound. Local senders clean this way; a reader shows no received
/// label carrying any such text ([`PresenceActivity::displayable`]).
fn clean_activity_label(label: &str) -> String {
    let characters: Vec<char> = label.chars().collect();
    let without_format: String = (0..characters.len())
        .filter(|&index| {
            !forbidden_activity_label_char_at(&characters, index)
                && !invisible_filler_char(characters[index])
        })
        .map(|index| characters[index])
        .collect();
    let mut cleaned = String::new();
    for token in without_format.split_whitespace() {
        if activity_label_token_is_private(token) {
            continue;
        }
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        cleaned.push_str(token);
    }
    truncate_activity_label(cleaned.trim())
}

impl PresenceActivity {
    pub const PLAYING: u8 = 0;
    pub const LISTENING: u8 = 1;
    pub const USING: u8 = 2;

    /// A local display name made safe for signing: format and bidi
    /// characters removed, URL tokens dropped, whitespace folded, bounded
    /// and shape-validated. `None` when nothing displayable remains.
    #[must_use]
    pub fn from_display_name(kind: u8, name: &str, started_at_ms: Option<u64>) -> Option<Self> {
        let label = BoundedString::new(clean_activity_label(name)).ok()?;
        let activity = Self {
            kind,
            label,
            started_at_ms,
        };
        activity.validate_shape().ok().map(|()| activity)
    }

    /// The label must hold something besides whitespace and invisible
    /// fillers, and may carry no control/format/bidi/zero-width character
    /// (outside an emoji sequence) or private token. This is a reader's rule
    /// for what it shows, not a shape rule of the state: a presence state
    /// whose activity fails it stays valid, its activity unshown
    /// ([`PresenceStateUnsigned::displayed_activity`]), so the rule can change
    /// later without refusing anyone's presence.
    pub fn validate_shape(&self) -> Result<(), PresenceStateShapeError> {
        let label = self.label.as_str();
        if label
            .chars()
            .all(|character| character.is_whitespace() || invisible_filler_char(character))
        {
            return Err(PresenceStateShapeError::EmptyActivityLabel);
        }
        let characters: Vec<char> = label.chars().collect();
        if (0..characters.len()).any(|index| forbidden_activity_label_char_at(&characters, index))
            || label
                .split_whitespace()
                .any(activity_label_token_is_private)
        {
            return Err(PresenceStateShapeError::InvalidActivityLabel);
        }
        if self.started_at_ms == Some(0) {
            return Err(PresenceStateShapeError::InvalidActivityStart);
        }
        Ok(())
    }
}

extensions! {
    /// A presence state's extension region (P-PRESENCE-SCALE D1). Every field is ignorable.
    pub struct PresenceStateExt {
        /// How often the device renews this state, in milliseconds, from just above
        /// [`PRESENCE_RENEWAL_MIN_MS`] to [`PRESENCE_RENEWAL_MAX_MS`]; absent means the
        /// shortest renewal.
        2 => renewal_ms: u64,
        /// Optional local mirror hint. It grants no authority, membership,
        /// history entitlement or key role; all ordinary validation remains.
        4 => mirror: (),
        /// Optional local Space-waker hint (#170). It grants no wake right:
        /// readers honour it only for an account that passes `grants_mirror`,
        /// and every ordinary validation remains.
        6 => waker: (),
        /// Optional activity status (2026-11-30). Ephemeral and ignorable:
        /// it grants no authority, and an older reader keeps it verbatim.
        8 => activity: PresenceActivity,
    }
}

/// What a member's device signs: who it is, in which Space, which
/// incarnation and which state of it, and last its extension region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub incarnation: PresenceIncarnation,
    /// Strictly increasing within `incarnation`, starting at 1.
    pub sequence: u64,
    pub flags: PresenceFlags,
    /// The signing device's clock when it made this state.
    pub created_at_ms: u64,
    pub ext: PresenceStateExt,
}

impl PresenceStateUnsigned {
    /// A signed preference hint only, independent of every authority check.
    #[must_use]
    pub fn mirror(&self) -> bool {
        self.ext.mirror.is_some()
    }
    /// A signed Space-waker hint only, independent of every authority check.
    #[must_use]
    pub fn waker(&self) -> bool {
        self.ext.waker.is_some()
    }
    /// The activity a reader shows: the state's own activity when it passes
    /// [`PresenceActivity::validate_shape`]. One that does not is ignored,
    /// never a reason to refuse the state.
    #[must_use]
    pub fn displayed_activity(&self) -> Option<&PresenceActivity> {
        self.ext
            .activity
            .as_ref()
            .filter(|activity| activity.validate_shape().is_ok())
    }
    pub fn validate_shape(&self) -> Result<(), PresenceStateShapeError> {
        if all_zero(self.room_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroRoomId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(PresenceStateShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.incarnation.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroIncarnation);
        }
        if self.sequence == 0 {
            return Err(PresenceStateShapeError::ZeroSequence);
        }
        if self.flags.contains(PresenceFlags::HIDDEN)
            && !self.flags.contains(PresenceFlags::OFFLINE)
        {
            return Err(PresenceStateShapeError::HiddenWithoutOffline);
        }
        if self.created_at_ms == 0 {
            return Err(PresenceStateShapeError::ZeroCreatedAt);
        }
        if self.ext.renewal_ms.is_some_and(|renewal| {
            renewal <= PRESENCE_RENEWAL_MIN_MS || renewal > PRESENCE_RENEWAL_MAX_MS
        }) {
            return Err(PresenceStateShapeError::InvalidRenewal);
        }
        // An offline or hidden state says the member is not here: it carries
        // no activity, so a signed hide or sign-off never leaks one.
        if self.ext.activity.is_some() && self.flags.contains(PresenceFlags::OFFLINE) {
            return Err(PresenceStateShapeError::ActivityWhileOffline);
        }
        // Checked here too, so a state inside a signed one or a frame keeps
        // the bound its own body has.
        if self.ext.encoded_len() > PRESENCE_STATE_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(PresenceStateShapeError::ExtensionTooLarge);
        }
        Ok(())
    }

    /// How often the device renews this state: its region's renewal, else
    /// [`PRESENCE_RENEWAL_MIN_MS`].
    #[must_use]
    pub fn renewal_ms(&self) -> u64 {
        self.ext.renewal_ms.unwrap_or(PRESENCE_RENEWAL_MIN_MS)
    }

    /// How long after its creation, clamped to its receipt, a receiver
    /// expires this state: two and a half renewals.
    #[must_use]
    pub fn expiry_ms(&self) -> u64 {
        self.renewal_ms().saturating_mul(5) / 2
    }

    /// The oldest this state may be and still count as fresh: its expiry
    /// plus [`ALLOWED_CLOCK_SKEW_MS`]. An older state is a replay or a stale
    /// copy; it is taken only as last-seen evidence and never forwarded.
    #[must_use]
    pub fn max_age_ms(&self) -> u64 {
        self.expiry_ms().saturating_add(ALLOWED_CLOCK_SKEW_MS)
    }

    /// The gossip topic this state travels on (ADR 0055 owner decision 37):
    /// its Space's governance scope id.
    pub fn topic(&self) -> Result<RoomScopeId, CanonicalWireError> {
        derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: self.room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
    }

    /// Whether this state is fresh at the receiver's `now_ms`: at most
    /// [`Self::max_age_ms`] old and at most [`ALLOWED_CLOCK_SKEW_MS`] ahead of
    /// `now_ms`, both bounds inclusive.
    #[must_use]
    pub fn is_fresh_at(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) <= self.max_age_ms()
            && self.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS
    }

    /// Whether this state replaces `held`, the state a receiver holds for the
    /// same device. Presence is per device of an account in a Space, so
    /// states of another room, account or device never supersede each other.
    /// Within one incarnation, a higher sequence supersedes; a state reusing
    /// the incarnation under another device generation supersedes nothing.
    /// Across incarnations, the later `created_at_ms` supersedes, and on a
    /// tie the greater incarnation.
    #[must_use]
    pub fn supersedes(&self, held: &Self) -> bool {
        if self.room_id != held.room_id
            || self.account_id != held.account_id
            || self.device_id != held.device_id
        {
            return false;
        }
        if self.incarnation == held.incarnation {
            return self.device_generation == held.device_generation
                && self.sequence > held.sequence;
        }
        (self.created_at_ms, self.incarnation) > (held.created_at_ms, held.incarnation)
    }
}

/// A presence state with its author device's Ed25519 signature under
/// `SignatureDomain::PresenceState`. The signature follows the state, so the
/// state's extension region sits inside this body with its length prefix: one
/// zero byte when it is empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPresenceState {
    pub version: WireVersion,
    pub unsigned: PresenceStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedPresenceState {
    pub fn validate_shape(&self) -> Result<(), PresenceStateShapeError> {
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for PresenceStateUnsigned {}
impl CanonicalBody for PresenceStateUnsigned {
    const BODY_NAME: &'static str = "presence-state-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PRESENCE_STATE_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = PRESENCE_STATE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        PresenceStateUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid presence state"))
    }
}

impl private::Sealed for SignedPresenceState {}
impl CanonicalBody for SignedPresenceState {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }

    const BODY_NAME: &'static str = "signed-presence-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SIGNED_PRESENCE_STATE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedPresenceState::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed presence state"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PresenceStateShapeError {
    #[error("presence state version does not match the current wire version")]
    VersionMismatch,
    #[error("presence state room id must not be zero")]
    ZeroRoomId,
    #[error("presence state account id must not be zero")]
    ZeroAccountId,
    #[error("presence state device id must not be zero")]
    ZeroDeviceId,
    #[error("presence state device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("presence state incarnation must not be zero")]
    ZeroIncarnation,
    #[error("presence state sequence must start at 1")]
    ZeroSequence,
    #[error("presence state flags carry an unknown bit")]
    UnknownFlags,
    #[error("a hidden presence state must also be offline")]
    HiddenWithoutOffline,
    #[error("presence state creation time must be nonzero")]
    ZeroCreatedAt,
    /// P-PRESENCE-SCALE D1.
    #[error("presence state renewal must be above one minute and at most ten")]
    InvalidRenewal,
    #[error("an offline or hidden presence state must carry no activity")]
    ActivityWhileOffline,
    #[error("presence activity label must not be empty")]
    EmptyActivityLabel,
    #[error("presence activity label carries a control character")]
    InvalidActivityLabel,
    #[error("presence activity start time must not be zero")]
    InvalidActivityStart,
    #[error("presence state extension region is over its caps")]
    ExtensionTooLarge,
    #[error("presence state device signature must not be zero")]
    ZeroSignature,
}

#[cfg(test)]
mod activity_forward_compat {
    use super::*;
    use crate::codec::ExtensionRegion;

    fn label(bytes: usize) -> BoundedString<PRESENCE_ACTIVITY_LABEL_BYTES> {
        BoundedString::new("a".repeat(bytes)).expect("within the label bound")
    }

    fn ext_with_activity(label_bytes: usize) -> PresenceStateExt {
        PresenceStateExt {
            activity: Some(PresenceActivity {
                kind: PresenceActivity::PLAYING,
                label: label(label_bytes),
                started_at_ms: Some(1_800_000_000_000),
            }),
            ..PresenceStateExt::default()
        }
    }

    fn unsigned(ext: PresenceStateExt) -> PresenceStateUnsigned {
        PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([9; RoomId::BYTE_LEN]),
            account_id: AccountId::from_bytes([1; AccountId::BYTE_LEN]),
            device_id: DeviceId::from_bytes([2; DeviceId::BYTE_LEN]),
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([3; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: 1_800_000_000_000,
            ext,
        }
    }

    #[test]
    fn activity_round_trips_through_the_presence_extension() {
        let ext = ext_with_activity(32);
        let bytes = postcard::to_allocvec(&ext).unwrap();
        let back: PresenceStateExt = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back, ext);
        assert_eq!(back.activity.unwrap().label.as_str(), "a".repeat(32));

        let body = encode_canonical_body(&unsigned(ext.clone())).unwrap();
        let decoded = crate::codec::decode_canonical_body::<PresenceStateUnsigned>(&body).unwrap();
        assert_eq!(decoded.ext, ext);
        assert!(decoded.validate_shape().is_ok());
    }

    #[test]
    fn an_old_reader_keeps_the_activity_field_verbatim() {
        use crate::codec::ExtensionRegion;

        crate::codec::extensions! {
            /// A reader from before activity status: renewal only.
            pub struct RenewalOnlyPresenceExt { 2 => renewal_ms: u64, 4 => mirror: (), 6 => waker: () }
        }

        let mut ext = ext_with_activity(24);
        ext.renewal_ms = Some(PRESENCE_RENEWAL_MIN_MS * 2);
        let bytes = postcard::to_allocvec(&ext).unwrap();
        let old: RenewalOnlyPresenceExt = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(old.renewal_ms, Some(PRESENCE_RENEWAL_MIN_MS * 2));
        assert_eq!(old.unknown_critical(), None);
        assert_eq!(old.unknown.len(), 1);
        assert_eq!(postcard::to_allocvec(&old).unwrap(), bytes);

        let new: PresenceStateExt =
            postcard::from_bytes(&postcard::to_allocvec(&old).unwrap()).unwrap();
        assert_eq!(new, ext);
    }

    #[test]
    fn the_label_bound_accepts_exact_and_rejects_plus_one() {
        assert!(
            ext_with_activity(PRESENCE_ACTIVITY_LABEL_BYTES)
                .activity
                .unwrap()
                .validate_shape()
                .is_ok()
        );
        assert!(
            BoundedString::<PRESENCE_ACTIVITY_LABEL_BYTES>::new(
                "a".repeat(PRESENCE_ACTIVITY_LABEL_BYTES + 1)
            )
            .is_err()
        );
        // The region bound still holds at the label's maximum with every hint.
        let mut ext = ext_with_activity(PRESENCE_ACTIVITY_LABEL_BYTES);
        ext.renewal_ms = Some(PRESENCE_RENEWAL_MAX_MS);
        ext.mirror = Some(());
        ext.waker = Some(());
        assert!(ext.encoded_len() <= PRESENCE_STATE_EXTENSION_BYTES);
        assert!(unsigned(ext).validate_shape().is_ok());
    }

    /// A label a reader will not show leaves the state valid, its activity
    /// ignored: the rule can change later without refusing anyone's presence.
    fn assert_ignored(ext: PresenceStateExt, error: PresenceStateShapeError) {
        let state = unsigned(ext);
        assert_eq!(state.validate_shape(), Ok(()));
        assert_eq!(state.displayed_activity(), None);
        assert_eq!(
            state.ext.activity.as_ref().unwrap().validate_shape(),
            Err(error)
        );
    }

    #[test]
    fn an_empty_control_or_zero_start_activity_is_ignored_not_refused() {
        for blank in ["   ", "\u{3164}", "\u{115F}\u{2800} \u{FFA0}"] {
            let mut ext = ext_with_activity(8);
            ext.activity.as_mut().unwrap().label = BoundedString::new(blank.to_owned()).unwrap();
            assert_ignored(ext, PresenceStateShapeError::EmptyActivityLabel);
        }

        let mut ext = ext_with_activity(8);
        ext.activity.as_mut().unwrap().label = BoundedString::new("bad\nname".to_owned()).unwrap();
        assert_ignored(ext, PresenceStateShapeError::InvalidActivityLabel);

        let mut ext = ext_with_activity(8);
        ext.activity.as_mut().unwrap().started_at_ms = Some(0);
        assert_ignored(ext, PresenceStateShapeError::InvalidActivityStart);

        let shown = unsigned(ext_with_activity(8));
        assert_eq!(shown.displayed_activity(), shown.ext.activity.as_ref());
    }

    #[test]
    fn an_offline_or_hidden_state_with_an_activity_is_refused() {
        for flags in [
            PresenceFlags::OFFLINE,
            PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
        ] {
            let mut state = unsigned(ext_with_activity(8));
            state.flags = flags;
            assert_eq!(
                state.validate_shape(),
                Err(PresenceStateShapeError::ActivityWhileOffline)
            );
            state.ext.activity = None;
            assert_eq!(state.validate_shape(), Ok(()));
        }
    }

    #[test]
    fn a_bidi_or_private_label_is_ignored_on_receive_and_cleaned_on_send() {
        for label in [
            "bad\u{202E}name",
            "zero\u{200B}width",
            "Song https://example.com/private",
            "Song WWW.example.com",
            "Song example.com",
            "Mix 192.168.1.20:8080/stream",
            "Song [fe80::1]",
            "Song fe80::1:2",
            "C:\\Users\\me\\song.mp3",
            "Track D:/music/a.flac",
            "Track /home/me/a.flac",
            "Track ~/a.flac",
            "Track \\\\server\\share",
        ] {
            let mut ext = ext_with_activity(8);
            ext.activity.as_mut().unwrap().label = BoundedString::new(label.to_owned()).unwrap();
            assert_ignored(ext, PresenceStateShapeError::InvalidActivityLabel);
        }
        for kept in ["Mr.Robot", "AC/DC", "Half-Life 2", "v1.2 build", "Ep. 4"] {
            let activity = PresenceActivity::from_display_name(PresenceActivity::USING, kept, None)
                .expect("a title stays");
            assert_eq!(activity.label.as_str(), kept);
        }

        let cleaned = PresenceActivity::from_display_name(
            PresenceActivity::PLAYING,
            "Song\u{202E} https://example.com/private www.example.com example.org 10.0.0.1 C:\\x /tmp/y  ",
            Some(1_800_000_000_000),
        )
        .expect("the display name still holds words");
        assert_eq!(cleaned.label.as_str(), "Song");
        assert_eq!(
            PresenceActivity::from_display_name(
                PresenceActivity::PLAYING,
                "https://example.com",
                None,
            ),
            None
        );
        assert_eq!(
            PresenceActivity::from_display_name(
                PresenceActivity::PLAYING,
                "\u{3164}\u{2800}",
                None
            ),
            None,
            "a label of fillers only is empty"
        );

        let long = format!(
            "{} https://example.com",
            "x".repeat(PRESENCE_ACTIVITY_LABEL_BYTES)
        );
        let cleaned = PresenceActivity::from_display_name(PresenceActivity::USING, &long, None)
            .expect("the long word is truncated");
        assert_eq!(cleaned.label.len(), PRESENCE_ACTIVITY_LABEL_BYTES);
    }

    #[test]
    fn emoji_joiner_and_presentation_sequences_stay_intact() {
        for emoji in [
            "Coding \u{1F468}\u{200D}\u{1F4BB}",
            "Love \u{2764}\u{FE0F}",
            "Rainbow \u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
            "Keycap 1\u{FE0F}\u{20E3}",
            "Family \u{1F469}\u{1F3FD}\u{200D}\u{1F467}",
        ] {
            let activity =
                PresenceActivity::from_display_name(PresenceActivity::USING, emoji, None)
                    .expect("an emoji label stays");
            assert_eq!(activity.label.as_str(), emoji);
            assert_eq!(activity.validate_shape(), Ok(()));
        }
        // A joiner or selector outside an emoji is still hidden text.
        for hidden in ["a\u{200D}b", "x\u{FE0F}y", "\u{200D}\u{1F308}"] {
            let mut ext = ext_with_activity(8);
            ext.activity.as_mut().unwrap().label = BoundedString::new(hidden.to_owned()).unwrap();
            assert_ignored(ext, PresenceStateShapeError::InvalidActivityLabel);
        }
    }

    #[test]
    fn a_presence_state_body_at_the_activity_region_bound_still_validates() {
        let mut ext = ext_with_activity(PRESENCE_ACTIVITY_LABEL_BYTES);
        ext.renewal_ms = Some(PRESENCE_RENEWAL_MAX_MS);
        ext.mirror = Some(());
        ext.waker = Some(());
        let body = encode_canonical_body(&unsigned(ext)).unwrap();
        assert!(crate::codec::decode_canonical_body::<PresenceStateUnsigned>(&body).is_ok());
    }
}

#[cfg(test)]
mod mirror_forward_compat {
    crate::codec::extensions! {pub struct RenewalOnlyExt {2 => renewal_ms:u64}}

    #[test]
    fn mirror_and_waker_even_hints_round_trip_through_the_renewal_only_reader() {
        use super::PresenceStateExt;
        use crate::codec::ExtensionRegion;
        // Independently assembled field2 renewal600000, then fields 4 and 6 as units.
        let bytes = [9, 2, 3, 0xc0, 0xcf, 0x24, 4, 0, 6, 0];
        let old: RenewalOnlyExt = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(old.renewal_ms, Some(600000));
        assert_eq!(
            old.unknown.iter().collect::<Vec<_>>(),
            vec![(4, [].as_slice()), (6, [].as_slice())]
        );
        assert_eq!(old.unknown_critical(), None);
        assert_eq!(postcard::to_allocvec(&old).unwrap(), bytes);
        let new: PresenceStateExt =
            postcard::from_bytes(&postcard::to_allocvec(&old).unwrap()).unwrap();
        assert_eq!(new.mirror, Some(()));
        assert_eq!(new.waker, Some(()));
        assert_eq!(new.renewal_ms, old.renewal_ms);
        assert_eq!(new.encoded_len(), 10);
        // Unit has exactly zero value bytes; nonempty field6 is malformed,
        // rather than silently ignored by a reader that now knows it.
        assert!(postcard::from_bytes::<PresenceStateExt>(&[3, 6, 1, 0]).is_err());
    }
}
