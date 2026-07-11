//! Versioned account-domain operation bodies carried by signed device operations.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBodyV1, CanonicalShapeError, decode_canonical_body, private},
    ids::{AccountId, DeliveryId, FriendRequestId, OperationId, PacketId},
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS,
        DISPLAY_NAME_BYTES, PROFILE_SMALL_AVATAR_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    wire::{AccountOperationKindV1, ActivityDirectionV1, PacketKindV1, WireVersionV1},
};

pub type OperationCausalParentsV1 = BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>;
pub type AccountOperationBodyV1 = BoundedBytes<ACCOUNT_OPERATION_BODY_BYTES>;
pub type ProfileDisplayNameV1 = BoundedString<DISPLAY_NAME_BYTES>;
pub type ProfileTextV1 = BoundedString<ABOUT_STATUS_BYTES>;
pub type ProfileSmallAvatarV1 = BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>;

// Every relationship `peer_account` is checked against the owning account by
// the reducer, which has the required owner context. Wire decoding cannot make
// that comparison without inventing authority context.

/// Explicit tagged carrier encoded inside `SignedOpV1.id_body.payload`.
///
/// The owning operation id is unavailable while this body is decoded, so the
/// reducer additionally verifies that `causal_parents` excludes that id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOperationPayloadV1 {
    pub version: WireVersionV1,
    pub operation_kind: AccountOperationKindV1,
    pub causal_parents: OperationCausalParentsV1,
    pub operation_body: AccountOperationBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSetV1 {
    pub version: WireVersionV1,
    pub revision: u64,
    pub profile_parents: OperationCausalParentsV1,
    pub display_name: ProfileDisplayNameV1,
    pub about: Option<ProfileTextV1>,
    pub status: Option<ProfileTextV1>,
    pub small_avatar: Option<ProfileSmallAvatarV1>,
}

/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRequestedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
}

/// The reducer validates every referenced operation's owner, peer, request and kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactAcceptedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestIgnoredV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactBlockedV1 {
    pub version: WireVersionV1,
    pub peer_account: AccountId,
    pub request_id: Option<FriendRequestId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactUnblockedV1 {
    pub version: WireVersionV1,
    pub peer_account: AccountId,
    pub blocked_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWithdrawnV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestExpiredV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ignored_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRemovedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub accepted_operation_id: OperationId,
}

/// Shared packet summary only; retry and delivery state remain store-owned.
/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketActivityV1 {
    pub version: WireVersionV1,
    pub direction: ActivityDirectionV1,
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub delivery_revision: u32,
    pub packet_kind: PacketKindV1,
    pub byte_count: u64,
}

impl AccountOperationPayloadV1 {
    fn validate_selected_body(&self) -> Result<(), CanonicalShapeError> {
        let bytes = self.operation_body.as_slice();
        let valid = if self.operation_kind == AccountOperationKindV1::PROFILE_SET {
            decode_canonical_body::<ProfileSetV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::CONTACT_REQUESTED {
            decode_canonical_body::<ContactRequestedV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::CONTACT_ACCEPTED {
            decode_canonical_body::<ContactAcceptedV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::REQUEST_IGNORED {
            decode_canonical_body::<RequestIgnoredV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::CONTACT_BLOCKED {
            decode_canonical_body::<ContactBlockedV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::CONTACT_UNBLOCKED {
            decode_canonical_body::<ContactUnblockedV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::REQUEST_WITHDRAWN {
            decode_canonical_body::<RequestWithdrawnV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::REQUEST_EXPIRED {
            decode_canonical_body::<RequestExpiredV1>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKindV1::CONTACT_REMOVED {
            decode_canonical_body::<ContactRemovedV1>(bytes).map(|_| ())
        } else {
            decode_canonical_body::<PacketActivityV1>(bytes).map(|_| ())
        };
        valid.map_err(|_| CanonicalShapeError::new("operation body does not match its kind"))
    }
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

impl private::Sealed for AccountOperationPayloadV1 {}
impl CanonicalBodyV1 for AccountOperationPayloadV1 {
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

impl private::Sealed for ProfileSetV1 {}
impl CanonicalBodyV1 for ProfileSetV1 {
    const BODY_NAME: &'static str = "profile-set-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.revision == 0 {
            return Err(CanonicalShapeError::new("profile revision must be nonzero"));
        }
        if !strictly_sorted(self.profile_parents.as_slice()) {
            return Err(CanonicalShapeError::new(
                "profile parents must be strictly sorted and unique",
            ));
        }
        Ok(())
    }
}

macro_rules! canonical_domain_body {
    ($($type:ty => $name:literal),+ $(,)?) => {
        $(
            impl private::Sealed for $type {}
            impl CanonicalBodyV1 for $type {
                const BODY_NAME: &'static str = $name;
                const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
            }
        )+
    };
}

canonical_domain_body!(
    ContactRequestedV1 => "contact-requested-v1",
    ContactAcceptedV1 => "contact-accepted-v1",
    RequestIgnoredV1 => "request-ignored-v1",
    ContactBlockedV1 => "contact-blocked-v1",
    ContactUnblockedV1 => "contact-unblocked-v1",
    RequestWithdrawnV1 => "request-withdrawn-v1",
    RequestExpiredV1 => "request-expired-v1",
    ContactRemovedV1 => "contact-removed-v1",
);

impl private::Sealed for PacketActivityV1 {}
impl CanonicalBodyV1 for PacketActivityV1 {
    const BODY_NAME: &'static str = "packet-activity-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.byte_count == 0 {
            return Err(CanonicalShapeError::new(
                "packet activity byte count must be nonzero",
            ));
        }
        Ok(())
    }
}
