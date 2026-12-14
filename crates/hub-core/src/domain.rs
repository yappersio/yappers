//! Versioned account-domain operation bodies carried by signed device operations.

use crate::codec::canonical_body;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        decode_canonical_body, extensions, private,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, OperationId, RoomId, RoomOperationId},
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_CHECKPOINT_BODY_BYTES, ACCOUNT_CHECKPOINT_COVERED_HEADS,
        ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES, ACCOUNT_CHECKPOINT_RETIRED_HEADS,
        ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS, DISPLAY_NAME_BYTES,
        PROFILE_BANNER_KEY_BYTES, PROFILE_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES,
        SIGNED_OP_DOMAIN_PAYLOAD_BYTES, SMALL_EXTENSION_BYTES, SPACE_DIRECTORY_BOOTSTRAP_HINTS,
        SPACE_DIRECTORY_JOINED_BYTES, SPACE_DIRECTORY_LEFT_BYTES,
    },
    profile_avatar::ProfileAvatarBlobRef,
    wire::{AccountOperationKind, SpaceDirectoryLeftReason, WireVersion},
};

pub type OperationCausalParents = BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>;
pub type AccountOperationBody = BoundedBytes<ACCOUNT_OPERATION_BODY_BYTES>;
pub type ProfileDisplayName = BoundedString<DISPLAY_NAME_BYTES>;
pub type ProfileText = BoundedString<ABOUT_STATUS_BYTES>;
pub type ProfileSmallAvatar = BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>;
/// The source selectors one account checkpoint covers, strictly sorted by selector.
pub type AccountCheckpointCoveredHeads =
    BoundedVec<AccountCheckpointCoveredHead, ACCOUNT_CHECKPOINT_COVERED_HEADS>;
/// H22: the revoked source selectors one account checkpoint retires, each with the head it was
/// retired at, strictly sorted by selector and disjoint from the covered ones.
pub type AccountCheckpointRetiredHeads =
    BoundedVec<AccountCheckpointCoveredHead, ACCOUNT_CHECKPOINT_RETIRED_HEADS>;

/// Rule H (AP-5): the covered-head indexes whose head operation a checkpoint carries as proof
/// only. Bit `index % 8` of byte `index / 8` marks covered head `index`, least-significant bit
/// first. A checkpoint covers at most [`ACCOUNT_CHECKPOINT_COVERED_HEADS`] heads, so the bitmap
/// marks every one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountCheckpointProofOnlyHeads([u8; ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES]);

impl Default for AccountCheckpointProofOnlyHeads {
    fn default() -> Self {
        Self([0; ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES])
    }
}

impl Serialize for AccountCheckpointProofOnlyHeads {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeTuple;
        let mut tuple = serializer.serialize_tuple(ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES)?;
        for byte in self.0 {
            tuple.serialize_element(&byte)?;
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for AccountCheckpointProofOnlyHeads {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct BitmapVisitor;

        impl<'de> serde::de::Visitor<'de> for BitmapVisitor {
            type Value = [u8; ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES];

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(
                    formatter,
                    "{} proof-only bitmap bytes",
                    ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES
                )
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut bytes = [0_u8; ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES];
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = seq.next_element()?.ok_or_else(|| {
                        serde::de::Error::invalid_length(index, &"a full proof-only bitmap")
                    })?;
                }
                Ok(bytes)
            }
        }

        deserializer
            .deserialize_tuple(ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES, BitmapVisitor)
            .map(Self)
    }
}

impl AccountCheckpointProofOnlyHeads {
    /// Marks `index`; returns false when the index is past the bitmap.
    pub fn mark(&mut self, index: usize) -> bool {
        let Some(byte) = self.0.get_mut(index / 8) else {
            return false;
        };
        *byte |= 1 << (index % 8);
        true
    }

    #[must_use]
    pub fn contains(&self, index: usize) -> bool {
        self.0
            .get(index / 8)
            .is_some_and(|byte| byte & (1 << (index % 8)) != 0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|byte| *byte == 0)
    }

    /// The marked indexes below `covered_len`, ascending.
    pub fn indexes(&self, covered_len: usize) -> impl Iterator<Item = usize> + '_ {
        self.0
            .iter()
            .enumerate()
            .flat_map(move |(byte_index, byte)| {
                (0..8).filter_map(move |bit| {
                    let index = byte_index * 8 + bit;
                    (index < covered_len && byte & (1 << bit) != 0).then_some(index)
                })
            })
    }

    /// Refuses a bitmap with a bit at or above the checkpoint's `covered_len`.
    pub fn validate_against(&self, covered_len: usize) -> Result<(), CanonicalShapeError> {
        if self.0.iter().enumerate().any(|(byte_index, byte)| {
            (0..8).any(|bit| byte & (1 << bit) != 0 && byte_index * 8 + bit >= covered_len)
        }) {
            return Err(CanonicalShapeError::new(
                "proof-only bits must be below the covered heads",
            ));
        }
        Ok(())
    }
}

extensions! {
    pub struct AccountCheckpointExt {
        /// Rule H (AP-5): covered-head indexes whose head operation the container carries as
        /// proof only. Such an operation proves the head but is never a current operation.
        /// Critical: a reader that does not know the field would pin the wrong current set.
        1 => proof_only: AccountCheckpointProofOnlyHeads,
        /// H22: revoked selectors this checkpoint retires instead of covering, each at the head
        /// whose whole history the checkpoint folds. A retired selector accepts no operation under
        /// the checkpoint, and Rule M no longer asks a later checkpoint to cover it. Critical: a
        /// reader that does not know the field would accept the retired selector's operations.
        3 => retired: AccountCheckpointRetiredHeads,
    }
}

/// Field 3 of an account checkpoint's extension region: the retired selectors (H22). Odd, so
/// critical: a build that does not know it refuses the checkpoint as unknown.
pub const ACCOUNT_CHECKPOINT_EXT_RETIRED: u16 = 3;

/// C25: the built-in backdrop a profile shows as its banner, by its catalog key: 1 to
/// [`PROFILE_BANNER_KEY_BYTES`] bytes of lowercase ASCII letters, digits and hyphens. It names a
/// backdrop each viewer draws from its own assets, never image bytes; a viewer that does not know
/// the key shows the default banner. A wire-decoded key is held to the length bound by its
/// `BoundedString`, and to the rest by its containing body's shape validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileBannerKey(BoundedString<PROFILE_BANNER_KEY_BYTES>);

impl ProfileBannerKey {
    /// Wraps `key`, refused unless it is a banner key within the bound.
    pub fn new(key: String) -> Result<Self, CanonicalShapeError> {
        let key = Self(BoundedString::new(key).map_err(|_| INVALID_BANNER_KEY)?);
        key.validate_shape()?;
        Ok(key)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let key = self.0.as_str();
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(INVALID_BANNER_KEY);
        }
        Ok(())
    }
}

const INVALID_BANNER_KEY: CanonicalShapeError = CanonicalShapeError::new("invalid banner key");
/// Member device endpoint hints of one `SPACE_DIRECTORY_JOINED` record, strictly
/// sorted and unique.
pub type SpaceDirectoryBootstrap =
    BoundedVec<(AccountId, IrohEndpointId), SPACE_DIRECTORY_BOOTSTRAP_HINTS>;

/// Explicit tagged carrier encoded inside `SignedOp.id_body.payload`.
///
/// The owning operation id is unavailable while this body is decoded, so the
/// reducer additionally verifies that `causal_parents` excludes that id. Every
/// operation body ends with its extension region; an operation of a kind this
/// build does not know, or whose body holds a critical field it does not
/// know, decodes as unknown (P-FORWARD-COMPAT).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOperationPayload {
    pub version: WireVersion,
    pub operation_kind: AccountOperationKind,
    pub causal_parents: OperationCausalParents,
    pub operation_body: AccountOperationBody,
    pub ext: crate::codec::OpaqueExtensions,
}

extensions! {
    pub struct ProfileSetExt {
        /// The photo's immutable blob reference; old readers ignore this optional field.
        2 => small_avatar_ref: ProfileAvatarBlobRef,
        /// The account declares itself automated (a bot, docs/design/bot-accounts.md):
        /// `Some(true)`, or absent for a person. Self-declared and signed by the account, so a
        /// modified client can leave it out; members still see what the account does, and
        /// moderators can kick it. Field 4 is even: an older reader keeps the profile.
        4 => automated: bool,
        /// The account's slash commands (docs/design/bot-accounts.md, "Commands"): the
        /// reference to its canonical command list, fetched by hash. Even: an older reader
        /// keeps the profile.
        6 => commands: crate::bot_commands::BotCommandsRef,
        /// Whether friends may send this account ephemeral pokes. Absent means false.
        8 => accepts_pokes: bool,
        /// An AI model operates this bot (docs/design/bot-mcp.md 5.8): `Some(true)`, or absent.
        /// Only an automated account sets it; its host sets it while an MCP grant is active and
        /// clears it when none is. Self-declared like `automated`. Even: an older reader keeps
        /// the profile.
        10 => ai_operated: bool,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSet {
    pub version: WireVersion,
    pub revision: u64,
    pub profile_parents: OperationCausalParents,
    pub display_name: ProfileDisplayName,
    pub about: Option<ProfileText>,
    pub status: Option<ProfileText>,
    /// `None` shows the default banner.
    pub banner: Option<ProfileBannerKey>,
    pub ext: ProfileSetExt,
}

/// The name and platform a device gives itself, shown to its own account's other devices only:
/// account-core operations travel between the account's devices and in its encrypted backup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLabel {
    pub name: BoundedString<DEVICE_LABEL_NAME_BYTES>,
    pub platform: BoundedString<DEVICE_LABEL_PLATFORM_BYTES>,
}

/// The longest device name a label carries, in bytes.
pub const DEVICE_LABEL_NAME_BYTES: usize = 64;
/// The longest platform name a label carries, in bytes.
pub const DEVICE_LABEL_PLATFORM_BYTES: usize = 16;

extensions! {
    pub struct DeviceFeaturesExt {
        /// This device's label; old readers keep it as an unknown ignorable field.
        2 => label: DeviceLabel,
    }
}

/// A device re-declares at most daily, so its newest declaration's signed `created_at_ms` is
/// the account's shared evidence of when that device last ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFeatures {
    pub version: WireVersion,
    pub features: u64,
    pub ext: DeviceFeaturesExt,
}

extensions! {
    pub struct SpaceDirectoryJoinedExt {
        /// The `SPACE_DIRECTORY_LEFT` record of this incarnation this joined
        /// record lists it again over: an explicit rejoin of a Space the
        /// directory hid while its governance still held the account a member
        /// (deep audit 2026-11-12, H1). Old readers ignore it.
        2 => relists_left: OperationId,
    }
}

/// One Space membership incarnation of the owning account, recorded in its
/// account core so every device of the account learns its Spaces (ADR 0055
/// plan slice S37a, owner decision 61). Navigation data only: the Space's
/// own operations remain the only membership authority. The directory folds
/// as a set of joined incarnations minus left ones, so the record carries no
/// causal parents; one naming a left record in `ext.relists_left` lists its
/// incarnation again over that record and every earlier one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDirectoryJoined {
    pub version: WireVersion,
    pub room_id: RoomId,
    /// The account's membership incarnation: the Space genesis for its
    /// owner, the accepting operation for anyone else.
    pub membership_operation_id: RoomOperationId,
    /// Up to four members' device endpoints known when this was authored,
    /// for a device that holds no state of the Space yet. Hints only.
    pub bootstrap: SpaceDirectoryBootstrap,
    pub ext: SpaceDirectoryJoinedExt,
}

/// Ends one incarnation a `SPACE_DIRECTORY_JOINED` record named. A later
/// `SPACE_DIRECTORY_JOINED` for the same incarnation revives it only when it
/// names this record, or a later left one of it, in `ext.relists_left`; a
/// rejoin is otherwise a new incarnation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDirectoryLeft {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub membership_operation_id: RoomOperationId,
    pub reason: SpaceDirectoryLeftReason,
    pub ext: OpaqueExtensions,
}

/// The head through which an account checkpoint folds one source selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCheckpointCoveredHead {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub source_seq: u64,
    pub operation_id: OperationId,
}

/// P-ACCOUNT-LOG AL4: a signed fold of the owning account's operations through `covered`.
///
/// Every operation at or below a covered head is superseded unless it is one of the current
/// operations: the ones that still decide state, counted by `current_count` and hashed by
/// [`derive_account_checkpoint_current_digest`]. A selector `covered` does not list is not
/// covered. `previous` names the checkpoint this one supersedes; the first has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCheckpoint {
    pub version: WireVersion,
    pub previous: Option<OperationId>,
    pub covered: AccountCheckpointCoveredHeads,
    pub current_count: u64,
    pub current_digest: [u8; 32],
    pub ext: AccountCheckpointExt,
}

impl AccountCheckpoint {
    /// The covered head of `(device_id, device_generation)`, if this checkpoint covers it.
    #[must_use]
    pub fn covered_head(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Option<&AccountCheckpointCoveredHead> {
        self.covered
            .as_slice()
            .binary_search_by_key(&(device_id, device_generation), |head| {
                (head.device_id, head.device_generation)
            })
            .ok()
            .map(|index| &self.covered.as_slice()[index])
    }

    /// H22: the head `(device_id, device_generation)` was retired at, if this checkpoint retires it.
    #[must_use]
    pub fn retired_head(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Option<&AccountCheckpointCoveredHead> {
        let retired = self.retired();
        retired
            .binary_search_by_key(&(device_id, device_generation), |head| {
                (head.device_id, head.device_generation)
            })
            .ok()
            .map(|index| &retired[index])
    }

    /// H22: the retired heads, empty when the checkpoint retires nothing.
    #[must_use]
    pub fn retired(&self) -> &[AccountCheckpointCoveredHead] {
        self.ext
            .retired
            .as_ref()
            .map_or(&[], |retired| retired.as_slice())
    }
}

/// The digest an account checkpoint pins its current operations by: BLAKE3 over their ids in
/// ascending order, then their count.
#[must_use]
pub fn derive_account_checkpoint_current_digest(current: &BTreeSet<OperationId>) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-checkpoint-current-set.v1");
    for operation_id in current {
        hasher.update(operation_id.as_bytes());
    }
    hasher.update(
        &u64::try_from(current.len())
            .unwrap_or(u64::MAX)
            .to_be_bytes(),
    );
    *hasher.finalize().as_bytes()
}

impl AccountOperationPayload {
    /// The body must decode as its kind's. A kind this build does not know, or a body it does not
    /// know, leaves the payload unknown.
    fn validate_selected_body(&self) -> Result<(), CanonicalShapeError> {
        let bytes = self.operation_body.as_slice();
        let valid = if self.operation_kind == AccountOperationKind::PROFILE_SET {
            decode_canonical_body::<ProfileSet>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SPACE_DIRECTORY_JOINED {
            decode_canonical_body::<SpaceDirectoryJoined>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SPACE_DIRECTORY_LEFT {
            decode_canonical_body::<SpaceDirectoryLeft>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ACCOUNT_CHECKPOINT {
            decode_canonical_body::<AccountCheckpoint>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SIBLING_WAKE_READS {
            decode_canonical_body::<crate::sibling_wake::SiblingWakeReads>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SIBLING_WAKE_STATE {
            decode_canonical_body::<crate::sibling_wake::SiblingWakeState>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::DEVICE_FEATURES {
            decode_canonical_body::<DeviceFeatures>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::RING_HOLDS {
            decode_canonical_body::<crate::ring_holds::RingHolds>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::READ_RECEIPTS {
            decode_canonical_body::<crate::read_receipts::ReadReceipts>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::PERSONAL_SOUNDS {
            decode_canonical_body::<crate::personal_sounds::PersonalSoundLibrary>(bytes)
                .map(|_| ())
        } else {
            return Err(CanonicalShapeError::unknown(self.operation_kind.code()));
        };
        valid.map_err(|error| match error {
            CanonicalWireError::Unknown(part) => CanonicalShapeError::from_unknown(part),
            _ => CanonicalShapeError::new("operation body does not match its kind"),
        })
    }
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

impl private::Sealed for AccountOperationPayload {}
impl CanonicalBody for AccountOperationPayload {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "account-operation-payload-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SIGNED_OP_DOMAIN_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !strictly_sorted(self.causal_parents.as_slice()) {
            return Err(CanonicalShapeError::new(
                "causal parents must be strictly sorted and unique",
            ));
        }
        self.validate_selected_body()
    }
}

impl private::Sealed for ProfileSet {}
impl CanonicalBody for ProfileSet {
    const BODY_NAME: &'static str = "profile-set-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = PROFILE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.revision == 0 {
            return Err(CanonicalShapeError::new("profile revision must be nonzero"));
        }
        if !strictly_sorted(self.profile_parents.as_slice()) {
            return Err(CanonicalShapeError::new(
                "profile parents must be strictly sorted and unique",
            ));
        }
        if let Some(banner) = &self.banner {
            banner.validate_shape()?;
        }
        if let Some(reference) = &self.ext.small_avatar_ref {
            reference.validate_shape()?;
        }
        if self.ext.automated == Some(false) {
            return Err(CanonicalShapeError::new(
                "an unset automated flag is absent, never false",
            ));
        }
        if self
            .ext
            .commands
            .is_some_and(|commands| !commands.is_valid())
        {
            return Err(CanonicalShapeError::new(
                "profile command list reference is invalid",
            ));
        }
        if self.ext.ai_operated == Some(false) {
            return Err(CanonicalShapeError::new(
                "an unset AI-operated flag is absent, never false",
            ));
        }
        if self.ext.ai_operated == Some(true) && self.ext.automated != Some(true) {
            return Err(CanonicalShapeError::new(
                "only an automated account is AI-operated",
            ));
        }
        if self.ext.accepts_pokes == Some(false) {
            return Err(CanonicalShapeError::new(
                "an unset poke flag is absent, never false",
            ));
        }
        Ok(())
    }
}

canonical_body!(
    DeviceFeatures,
    "device-features-v1",
    ACCOUNT_OPERATION_BODY_BYTES;
    ext = SMALL_EXTENSION_BYTES
);

/// Whether a Space directory record's room and incarnation are both
/// nonzero.
fn space_directory_selectors_are_valid(
    room_id: RoomId,
    membership_operation_id: RoomOperationId,
) -> bool {
    room_id.as_bytes() != &[0; 32] && membership_operation_id.as_bytes() != &[0; 32]
}

impl private::Sealed for SpaceDirectoryJoined {}
impl CanonicalBody for SpaceDirectoryJoined {
    const BODY_NAME: &'static str = "space-directory-joined-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SPACE_DIRECTORY_JOINED_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !space_directory_selectors_are_valid(self.room_id, self.membership_operation_id)
            || self
                .ext
                .relists_left
                .is_some_and(|left| left.as_bytes() == &[0; 32])
        {
            return Err(CanonicalShapeError::new(
                "space directory selectors must be nonzero",
            ));
        }
        validate_space_directory_bootstrap(&self.bootstrap)
    }
}

impl private::Sealed for SpaceDirectoryLeft {}
impl CanonicalBody for SpaceDirectoryLeft {
    const BODY_NAME: &'static str = "space-directory-left-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SPACE_DIRECTORY_LEFT_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !space_directory_selectors_are_valid(self.room_id, self.membership_operation_id) {
            return Err(CanonicalShapeError::new(
                "space directory selectors must be nonzero",
            ));
        }
        Ok(())
    }
}

impl private::Sealed for AccountCheckpoint {}
impl CanonicalBody for AccountCheckpoint {
    const BODY_NAME: &'static str = "account-checkpoint-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ACCOUNT_CHECKPOINT_BODY_BYTES;
    // H22: the region may fill what the core leaves of the body bound, so covered and retired
    // heads share it; `MAX_BODY_BYTES` still bounds the whole body.
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = ACCOUNT_CHECKPOINT_BODY_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let covered = self.covered.as_slice();
        if covered.is_empty() {
            return Err(CanonicalShapeError::new(
                "an account checkpoint covers at least one selector",
            ));
        }
        if !covered.windows(2).all(|pair| {
            (pair[0].device_id, pair[0].device_generation)
                < (pair[1].device_id, pair[1].device_generation)
        }) {
            return Err(CanonicalShapeError::new(
                "covered heads must be strictly sorted and unique by selector",
            ));
        }
        if covered
            .iter()
            .any(|head| head.device_generation == 0 || head.source_seq == 0)
        {
            return Err(CanonicalShapeError::new(
                "covered head generation and sequence must be nonzero",
            ));
        }
        if let Some(proof_only) = &self.ext.proof_only {
            if proof_only.is_empty() {
                return Err(CanonicalShapeError::new(
                    "a present proof-only bitmap marks at least one head",
                ));
            }
            proof_only.validate_against(covered.len())?;
        }
        if let Some(retired) = &self.ext.retired {
            validate_retired_heads(covered, retired.as_slice())?;
        }
        Ok(())
    }
}

/// H22: a present retired list names at least one selector, strictly sorted and unique, with
/// nonzero generation and sequence, and none of them covered by the same checkpoint.
fn validate_retired_heads(
    covered: &[AccountCheckpointCoveredHead],
    retired: &[AccountCheckpointCoveredHead],
) -> Result<(), CanonicalShapeError> {
    if retired.is_empty() {
        return Err(CanonicalShapeError::new(
            "a present retired list names at least one selector",
        ));
    }
    let key = |head: &AccountCheckpointCoveredHead| (head.device_id, head.device_generation);
    if !retired.windows(2).all(|pair| key(&pair[0]) < key(&pair[1])) {
        return Err(CanonicalShapeError::new(
            "retired heads must be strictly sorted and unique by selector",
        ));
    }
    if retired
        .iter()
        .any(|head| head.device_generation == 0 || head.source_seq == 0)
    {
        return Err(CanonicalShapeError::new(
            "retired head generation and sequence must be nonzero",
        ));
    }
    // Both lists are sorted: one merge walk finds a selector in both.
    let (mut left, mut right) = (0, 0);
    while left < covered.len() && right < retired.len() {
        match key(&covered[left]).cmp(&key(&retired[right])) {
            std::cmp::Ordering::Less => left += 1,
            std::cmp::Ordering::Greater => right += 1,
            std::cmp::Ordering::Equal => {
                return Err(CanonicalShapeError::new(
                    "a selector is either covered or retired, never both",
                ));
            }
        }
    }
    Ok(())
}

/// A bootstrap hint list is strictly sorted, unique and free of zero
/// selectors. Shared with the account view, which carries the list as is.
pub(crate) fn validate_space_directory_bootstrap(
    bootstrap: &SpaceDirectoryBootstrap,
) -> Result<(), CanonicalShapeError> {
    let hints = bootstrap.as_slice();
    if !strictly_sorted(hints) {
        return Err(CanonicalShapeError::new(
            "space directory bootstrap hints must be strictly sorted and unique",
        ));
    }
    if hints.iter().any(|(account_id, endpoint_id)| {
        account_id.as_bytes() == &[0; 32] || endpoint_id.as_bytes() == &[0; 32]
    }) {
        return Err(CanonicalShapeError::new(
            "space directory bootstrap hints must be nonzero",
        ));
    }
    Ok(())
}
