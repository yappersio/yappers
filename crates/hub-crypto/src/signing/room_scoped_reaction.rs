//! #51: the reactor device's signature over a reaction state. Members relay
//! each other's states, so the signature is what binds a forwarded state to
//! its reactor account's device.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    manifest::DeviceManifest,
    room_scoped_reaction::{RoomScopedReactionState, RoomScopedReactionStateUnsigned},
    wire::WireVersion,
};

pub(crate) fn sign_room_scoped_reaction_state(
    key: &SigningSecret,
    unsigned: RoomScopedReactionStateUnsigned,
) -> Result<RoomScopedReactionState, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        super::sign_canonical(key, SignatureDomain::RoomScopedReactionState, &unsigned)?;
    Ok(RoomScopedReactionState {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape, that `manifest` is the reactor account's, that the signer
/// is one of its active devices under the state's generation, and the
/// signature. Whether `manifest` is the account's current accepted one, and
/// the reactor's standing, are the receiver's separate checks.
pub fn verify_room_scoped_reaction_state(
    state: &RoomScopedReactionState,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let unsigned = &state.unsigned;
    if manifest.id_body.account_id != unsigned.reactor_account_id {
        return Err(CryptoError::SelectorMismatch);
    }
    let signer = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.device_id
                && entry.device_generation == unsigned.device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    super::verify_canonical(
        signer.signing_public_key,
        SignatureDomain::RoomScopedReactionState,
        unsigned,
        state.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        channel_reaction::ChannelReactionEmoji,
        codec::{decode_canonical_body, encode_canonical_body},
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, MailboxInboxId, RoomChannelId, RoomId, RoomOperationId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        room_scoped_reaction::{
            ReactedEmoji, ReactionSealHeader, ReactionSetPayload, ReactionStateExt,
            RoomScopedReactionStateUnsigned, seal_aad,
        },
        wire::WireVersion,
    };

    use super::verify_room_scoped_reaction_state;
    use crate::{
        ChannelEpochKey, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
        open_reaction_set, seal_reaction_set,
    };

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }

    const ACCOUNT: AccountId = AccountId::from_bytes([0x23; 32]);

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(seed)).unwrap()
    }

    fn manifest(devices: &[&DeviceKeyBundle]) -> DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(
                devices
                    .iter()
                    .map(|device| ActiveDeviceEntry {
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                        signing_public_key: device.signing_key().public_key(),
                        encryption_public_key: device.encryption_key().public_key(),
                        iroh_endpoint_id: IrohEndpointId::from_bytes(
                            *device.device_id().as_bytes(),
                        ),
                    })
                    .collect(),
            )
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([0x25; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    const HEADER: ReactionSealHeader = ReactionSealHeader {
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
        reactor_account_id: ACCOUNT,
    };

    fn set() -> Vec<u8> {
        encode_canonical_body(&ReactionSetPayload {
            version: WireVersion::new(),
            reactions: BoundedVec::new(vec![ReactedEmoji {
                emoji: ChannelReactionEmoji::new("\u{1F44D}".to_owned()).unwrap(),
                reacted_at_ms: 5,
            }])
            .unwrap(),
        })
        .unwrap()
    }

    fn unsigned(
        author: &DeviceKeyBundle,
        key: &ChannelEpochKey,
        revision: u64,
    ) -> RoomScopedReactionStateUnsigned {
        let aad = seal_aad(&HEADER, author.device_id(), author.generation(), revision);
        RoomScopedReactionStateUnsigned {
            version: WireVersion::new(),
            room_id: HEADER.room_id,
            channel_id: HEADER.channel_id,
            target_create_operation_id: HEADER.target_create_operation_id,
            reactor_account_id: ACCOUNT,
            membership_operation_id: RoomOperationId::from_bytes([10; 32]),
            device_id: author.device_id(),
            device_generation: author.generation(),
            revision,
            sealed: seal_reaction_set(key, &HEADER, &aad, &set(), &mut FixedEntropy(9)).unwrap(),
            ext: ReactionStateExt::default(),
        }
    }

    #[test]
    fn a_reaction_state_verifies_against_its_reactor_device_only() {
        let key = ChannelEpochKey::try_from_bytes([7; 32]).unwrap();
        let author = device(5);
        let other = device(6);
        let signed = author
            .sign_room_scoped_reaction_state(unsigned(&author, &key, 1))
            .unwrap();
        verify_room_scoped_reaction_state(&signed, &manifest(&[&author])).unwrap();
        assert!(matches!(
            verify_room_scoped_reaction_state(&signed, &manifest(&[&other])),
            Err(CryptoError::SelectorMismatch)
        ));
        let mut tampered = signed.clone();
        tampered.unsigned.revision = 2;
        assert!(matches!(
            verify_room_scoped_reaction_state(&tampered, &manifest(&[&author])),
            Err(CryptoError::InvalidSignature)
        ));
        assert!(matches!(
            other.sign_room_scoped_reaction_state(unsigned(&author, &key, 1)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
    }

    #[test]
    fn a_reaction_set_opens_only_under_its_key_and_clear_fields() {
        let key = ChannelEpochKey::try_from_bytes([7; 32]).unwrap();
        let author = device(5);
        let state = unsigned(&author, &key, 3);
        assert_eq!(open_reaction_set(&key, &state).unwrap(), set());
        let payload: ReactionSetPayload =
            decode_canonical_body(&open_reaction_set(&key, &state).unwrap()).unwrap();
        assert_eq!(payload.reactions.len(), 1);
        let wrong = ChannelEpochKey::try_from_bytes([8; 32]).unwrap();
        assert!(open_reaction_set(&wrong, &state).is_err());
        // A seal lifted onto another revision, target or reactor fails.
        for changed in [
            RoomScopedReactionStateUnsigned {
                revision: 4,
                ..state.clone()
            },
            RoomScopedReactionStateUnsigned {
                target_create_operation_id: RoomOperationId::from_bytes([4; 32]),
                ..state.clone()
            },
            RoomScopedReactionStateUnsigned {
                reactor_account_id: AccountId::from_bytes([9; 32]),
                ..state.clone()
            },
        ] {
            assert!(open_reaction_set(&key, &changed).is_err());
        }
    }
}
