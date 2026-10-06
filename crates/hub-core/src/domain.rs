//! Versioned account-domain operation bodies carried by signed device operations.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        decode_canonical_body, private,
    },
    ids::{
        AccountId, DeliveryId, FriendRequestId, IrohEndpointId, OperationId, PacketId, RoomId,
        RoomOperationId,
    },
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS,
        DISPLAY_NAME_BYTES, PROFILE_BANNER_KEY_BYTES, PROFILE_EXTENSION_BYTES,
        PROFILE_SMALL_AVATAR_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES, SMALL_EXTENSION_BYTES,
        SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_JOINED_BYTES, SPACE_DIRECTORY_LEFT_BYTES,
    },
    wire::{
        AccountOperationKind, ActivityDirection, ContentType, PacketKind, SpaceDirectoryLeftReason,
        WireVersion,
    },
};

pub type OperationCausalParents = BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>;
pub type AccountOperationBody = BoundedBytes<ACCOUNT_OPERATION_BODY_BYTES>;
pub type ProfileDisplayName = BoundedString<DISPLAY_NAME_BYTES>;
pub type ProfileText = BoundedString<ABOUT_STATUS_BYTES>;
pub type ProfileSmallAvatar = BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>;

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

// Every relationship `peer_account` is checked against the owning account by
// the reducer, which has the required owner context. Wire decoding cannot make
// that comparison without inventing authority context.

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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSet {
    pub version: WireVersion,
    pub revision: u64,
    pub profile_parents: OperationCausalParents,
    pub display_name: ProfileDisplayName,
    pub about: Option<ProfileText>,
    pub status: Option<ProfileText>,
    pub small_avatar: Option<ProfileSmallAvatar>,
    /// `None` shows the default banner. A frozen tail field (P-FORWARD-COMPAT D5): always
    /// encoded, and read as `None` from a body stored before it.
    pub banner: Option<ProfileBannerKey>,
    pub ext: OpaqueExtensions,
}

/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRequested {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub ext: OpaqueExtensions,
}

/// The reducer validates every referenced operation's owner, peer, request and kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactAccepted {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRequestIgnored {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContactBlocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub request_id: Option<FriendRequestId>,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContactUnblocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub blocked_operation_id: OperationId,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWithdrawn {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRequestExpired {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ignored_operation_id: Option<OperationId>,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRemoved {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub accepted_operation_id: OperationId,
    pub ext: OpaqueExtensions,
}

/// Shared packet summary only; retry and delivery state remain store-owned.
/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketActivity {
    pub version: WireVersion,
    pub direction: ActivityDirection,
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub delivery_revision: u32,
    pub packet_kind: PacketKind,
    pub content_type: ContentType,
    pub byte_count: u64,
    pub ext: OpaqueExtensions,
}

/// Cumulative lower bound for retained activity document coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityRetentionCheckpoint {
    pub version: WireVersion,
    pub minimum_partition: u32,
    pub minimum_generation: u32,
    pub ext: OpaqueExtensions,
}

/// One Space membership incarnation of the owning account, recorded in its
/// account core so every device of the account learns its Spaces (ADR 0055
/// plan slice S37a, owner decision 61). Navigation data only: the Space's
/// own operations remain the only membership authority. The directory folds
/// as a set of joined incarnations minus left ones, so the record carries no
/// causal parents.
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
    pub ext: OpaqueExtensions,
}

/// Ends one incarnation a `SPACE_DIRECTORY_JOINED` record named. A later
/// `SPACE_DIRECTORY_JOINED` for the same incarnation never revives it; a
/// rejoin is a new incarnation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDirectoryLeft {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub membership_operation_id: RoomOperationId,
    pub reason: SpaceDirectoryLeftReason,
    pub ext: OpaqueExtensions,
}

pub(crate) fn activity_retention_coordinates_are_valid(
    minimum_partition: u32,
    minimum_generation: u32,
) -> bool {
    let year = minimum_partition / 100;
    let month = minimum_partition % 100;
    (2000..=9999).contains(&year) && (1..=12).contains(&month) && minimum_generation != 0
}

impl AccountOperationPayload {
    /// The body must decode as its kind's. A kind this build does not know, or a body it does not
    /// know, leaves the payload unknown.
    fn validate_selected_body(&self) -> Result<(), CanonicalShapeError> {
        let bytes = self.operation_body.as_slice();
        let valid = if self.operation_kind == AccountOperationKind::PROFILE_SET {
            decode_canonical_body::<ProfileSet>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_REQUESTED {
            decode_canonical_body::<ContactRequested>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_ACCEPTED {
            decode_canonical_body::<ContactAccepted>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_IGNORED {
            decode_canonical_body::<AccountRequestIgnored>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_BLOCKED {
            decode_canonical_body::<AccountContactBlocked>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_UNBLOCKED {
            decode_canonical_body::<AccountContactUnblocked>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_WITHDRAWN {
            decode_canonical_body::<RequestWithdrawn>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_EXPIRED {
            decode_canonical_body::<AccountRequestExpired>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_REMOVED {
            decode_canonical_body::<ContactRemoved>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ACTIVITY_PACKET {
            decode_canonical_body::<PacketActivity>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT {
            decode_canonical_body::<ActivityRetentionCheckpoint>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SPACE_DIRECTORY_JOINED {
            decode_canonical_body::<SpaceDirectoryJoined>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::SPACE_DIRECTORY_LEFT {
            decode_canonical_body::<SpaceDirectoryLeft>(bytes).map(|_| ())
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
    const BODY_NAME: &'static str = "account-operation-payload-v1";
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
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = PROFILE_EXTENSION_BYTES;
    // `banner`.
    const FROZEN_TAIL_FIELDS: usize = 1;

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
        Ok(())
    }
}

macro_rules! canonical_domain_body {
    ($($type:ty => $name:literal),+ $(,)?) => {
        $(
            impl private::Sealed for $type {}
            impl CanonicalBody for $type {
                const BODY_NAME: &'static str = $name;
                const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
                const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

                fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                    Some(&self.ext)
                }
            }
        )+
    };
}

canonical_domain_body!(
    ContactRequested => "contact-requested-v1",
    ContactAccepted => "contact-accepted-v1",
    AccountRequestIgnored => "request-ignored-v1",
    AccountContactBlocked => "contact-blocked-v1",
    AccountContactUnblocked => "contact-unblocked-v1",
    RequestWithdrawn => "request-withdrawn-v1",
    AccountRequestExpired => "request-expired-v1",
    ContactRemoved => "contact-removed-v1",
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
    const MAX_BODY_BYTES: usize = SPACE_DIRECTORY_JOINED_BYTES + SMALL_EXTENSION_BYTES;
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
        validate_space_directory_bootstrap(&self.bootstrap)
    }
}

impl private::Sealed for SpaceDirectoryLeft {}
impl CanonicalBody for SpaceDirectoryLeft {
    const BODY_NAME: &'static str = "space-directory-left-v1";
    const MAX_BODY_BYTES: usize = SPACE_DIRECTORY_LEFT_BYTES + SMALL_EXTENSION_BYTES;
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

impl private::Sealed for PacketActivity {}
impl CanonicalBody for PacketActivity {
    const BODY_NAME: &'static str = "packet-activity-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.byte_count == 0 {
            return Err(CanonicalShapeError::new(
                "packet activity byte count must be nonzero",
            ));
        }
        Ok(())
    }
}

impl private::Sealed for ActivityRetentionCheckpoint {}
impl CanonicalBody for ActivityRetentionCheckpoint {
    const BODY_NAME: &'static str = "activity-retention-checkpoint-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !activity_retention_coordinates_are_valid(
            self.minimum_partition,
            self.minimum_generation,
        ) {
            return Err(CanonicalShapeError::new(
                "activity retention floor must use a valid YYYYMM from 2000 through 9999 and a nonzero generation",
            ));
        }
        Ok(())
    }
}
