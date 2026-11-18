//! Polls: the author's and voters' device signatures over Space poll states.
//! Members relay each other's states, so the signature binds a forwarded
//! definition, vote or end to its account's device.

use crate::CryptoError;
use hub_core::{
    domains::SignatureDomain,
    manifest::DeviceManifest,
    room_scoped_poll::{
        RoomScopedPollDefinitionState, RoomScopedPollDefinitionStateUnsigned,
        RoomScopedPollEndState, RoomScopedPollEndStateUnsigned, RoomScopedPollVoteState,
        RoomScopedPollVoteStateUnsigned,
    },
};

signed_body! {
    RoomScopedPollDefinitionState, RoomScopedPollDefinitionStateUnsigned, RoomScopedPollDefinitionState, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
}

signed_body! {
    RoomScopedPollVoteState, RoomScopedPollVoteStateUnsigned, RoomScopedPollVoteState, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
}

signed_body! {
    RoomScopedPollEndState, RoomScopedPollEndStateUnsigned, RoomScopedPollEndState, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
}

/// Checks shape, that `manifest` is the author account's, that the signer is
/// one of its active devices under the state's generation, and the signature.
/// Whether `manifest` is the account's current accepted one, and the author's
/// standing and target, are the receiver's separate checks.
pub fn verify_room_scoped_poll_definition_state(
    state: &RoomScopedPollDefinitionState,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let unsigned = &state.unsigned;
    verify_poll_device(
        manifest,
        unsigned.author_account_id,
        unsigned.device_id,
        unsigned.device_generation,
    )?;
    super::verify_canonical(
        poll_device_key(manifest, unsigned.device_id, unsigned.device_generation)?,
        SignatureDomain::RoomScopedPollDefinitionState,
        unsigned,
        state.device_signature,
    )
}

/// The vote state's counterpart of
/// [`verify_room_scoped_poll_definition_state`].
pub fn verify_room_scoped_poll_vote_state(
    state: &RoomScopedPollVoteState,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let unsigned = &state.unsigned;
    verify_poll_device(
        manifest,
        unsigned.voter_account_id,
        unsigned.device_id,
        unsigned.device_generation,
    )?;
    super::verify_canonical(
        poll_device_key(manifest, unsigned.device_id, unsigned.device_generation)?,
        SignatureDomain::RoomScopedPollVoteState,
        unsigned,
        state.device_signature,
    )
}

/// The end state's counterpart of
/// [`verify_room_scoped_poll_definition_state`].
pub fn verify_room_scoped_poll_end_state(
    state: &RoomScopedPollEndState,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let unsigned = &state.unsigned;
    verify_poll_device(
        manifest,
        unsigned.author_account_id,
        unsigned.device_id,
        unsigned.device_generation,
    )?;
    super::verify_canonical(
        poll_device_key(manifest, unsigned.device_id, unsigned.device_generation)?,
        SignatureDomain::RoomScopedPollEndState,
        unsigned,
        state.device_signature,
    )
}

fn verify_poll_device(
    manifest: &DeviceManifest,
    account_id: hub_core::ids::AccountId,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> Result<(), CryptoError> {
    if manifest.id_body.account_id != account_id {
        return Err(CryptoError::SelectorMismatch);
    }
    poll_device_key(manifest, device_id, device_generation).map(|_| ())
}

fn poll_device_key(
    manifest: &DeviceManifest,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> Result<hub_core::wire::Ed25519PublicKey, CryptoError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
        .map(|entry| entry.signing_public_key)
        .ok_or(CryptoError::SelectorMismatch)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        codec::{decode_canonical_body, encode_canonical_body},
        direct_message::{PollExt, PollOption, PollOptions, PollQuestion},
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        room_scoped_poll::{
            PollDefinitionPayload, PollDefinitionSealHeader, PollEndStateExt, PollVoteExt,
            PollVotePayload, PollVoteSealHeader, PollVoteStateExt,
            RoomScopedPollDefinitionStateUnsigned, RoomScopedPollEndStateUnsigned,
            RoomScopedPollVoteStateUnsigned, definition_seal_aad, vote_seal_aad,
        },
        wire::WireVersion,
    };

    use super::{
        verify_room_scoped_poll_definition_state, verify_room_scoped_poll_end_state,
        verify_room_scoped_poll_vote_state,
    };
    use crate::{
        ChannelEpochKey, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
        open_poll_definition, open_poll_vote, seal_poll_definition, seal_poll_vote,
    };

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    const ACCOUNT: AccountId = AccountId::from_bytes([0x23; 32]);

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(seed)).unwrap()
    }

    fn manifest(devices: &[&DeviceKeyBundle]) -> DeviceManifest {
        let id_body = ManifestIdBody {
            ext: Default::default(),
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
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn definition_payload() -> PollDefinitionPayload {
        PollDefinitionPayload {
            version: WireVersion::new(),
            question: PollQuestion::new("Lunch?".to_owned()).unwrap(),
            options: PollOptions::new(vec![
                PollOption::new("Pizza".to_owned()).unwrap(),
                PollOption::new("Sushi".to_owned()).unwrap(),
            ])
            .unwrap(),
            multiple: false,
            show_voters: true,
            ends_at_ms: Some(5_000),
            ext: PollExt::default(),
        }
    }

    fn vote_payload() -> PollVotePayload {
        PollVotePayload {
            version: WireVersion::new(),
            choices: 0b10,
            ext: PollVoteExt::default(),
        }
    }

    const DEFINITION_HEADER: PollDefinitionSealHeader = PollDefinitionSealHeader {
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
        author_account_id: ACCOUNT,
    };

    const VOTE_HEADER: PollVoteSealHeader = PollVoteSealHeader {
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
        voter_account_id: ACCOUNT,
    };

    fn definition(
        author: &DeviceKeyBundle,
        key: &ChannelEpochKey,
    ) -> RoomScopedPollDefinitionStateUnsigned {
        let aad = definition_seal_aad(&DEFINITION_HEADER, author.device_id(), author.generation());
        let payload = encode_canonical_body(&definition_payload()).unwrap();
        RoomScopedPollDefinitionStateUnsigned {
            version: WireVersion::new(),
            room_id: DEFINITION_HEADER.room_id,
            channel_id: DEFINITION_HEADER.channel_id,
            target_create_operation_id: DEFINITION_HEADER.target_create_operation_id,
            author_account_id: ACCOUNT,
            membership_operation_id: RoomOperationId::from_bytes([10; 32]),
            device_id: author.device_id(),
            device_generation: author.generation(),
            sealed: seal_poll_definition(
                key,
                &DEFINITION_HEADER,
                &aad,
                &payload,
                &mut FixedEntropy(9),
            )
            .unwrap(),
            ext: Default::default(),
        }
    }

    fn vote(
        voter: &DeviceKeyBundle,
        key: &ChannelEpochKey,
        revision: u64,
    ) -> RoomScopedPollVoteStateUnsigned {
        let aad = vote_seal_aad(
            &VOTE_HEADER,
            voter.device_id(),
            voter.generation(),
            revision,
            4_000,
        );
        let payload = encode_canonical_body(&vote_payload()).unwrap();
        RoomScopedPollVoteStateUnsigned {
            version: WireVersion::new(),
            room_id: VOTE_HEADER.room_id,
            channel_id: VOTE_HEADER.channel_id,
            target_create_operation_id: VOTE_HEADER.target_create_operation_id,
            voter_account_id: ACCOUNT,
            membership_operation_id: RoomOperationId::from_bytes([10; 32]),
            device_id: voter.device_id(),
            device_generation: voter.generation(),
            revision,
            voted_at_ms: 4_000,
            sealed: seal_poll_vote(key, &VOTE_HEADER, &aad, &payload, &mut FixedEntropy(9))
                .unwrap(),
            ext: PollVoteStateExt::default(),
        }
    }

    fn end(author: &DeviceKeyBundle) -> RoomScopedPollEndStateUnsigned {
        RoomScopedPollEndStateUnsigned {
            version: WireVersion::new(),
            room_id: DEFINITION_HEADER.room_id,
            channel_id: DEFINITION_HEADER.channel_id,
            target_create_operation_id: DEFINITION_HEADER.target_create_operation_id,
            author_account_id: ACCOUNT,
            membership_operation_id: RoomOperationId::from_bytes([10; 32]),
            device_id: author.device_id(),
            device_generation: author.generation(),
            ended_at_ms: 6_000,
            ext: PollEndStateExt::default(),
        }
    }

    #[test]
    fn poll_states_verify_only_against_their_own_account_device() {
        let key = ChannelEpochKey::try_from_bytes([7; 32]).unwrap();
        let author = device(5);
        let other = device(6);
        let signed_definition = author
            .sign_room_scoped_poll_definition_state(definition(&author, &key))
            .unwrap();
        verify_room_scoped_poll_definition_state(&signed_definition, &manifest(&[&author]))
            .unwrap();
        assert!(matches!(
            verify_room_scoped_poll_definition_state(&signed_definition, &manifest(&[&other])),
            Err(CryptoError::SelectorMismatch)
        ));
        let mut tampered = signed_definition.clone();
        tampered.unsigned.target_create_operation_id = RoomOperationId::from_bytes([4; 32]);
        assert!(matches!(
            verify_room_scoped_poll_definition_state(&tampered, &manifest(&[&author])),
            Err(CryptoError::InvalidSignature)
        ));

        let signed_vote = author
            .sign_room_scoped_poll_vote_state(vote(&author, &key, 1))
            .unwrap();
        verify_room_scoped_poll_vote_state(&signed_vote, &manifest(&[&author])).unwrap();
        assert!(matches!(
            verify_room_scoped_poll_vote_state(&signed_vote, &manifest(&[&other])),
            Err(CryptoError::SelectorMismatch)
        ));

        let signed_end = author
            .sign_room_scoped_poll_end_state(end(&author))
            .unwrap();
        verify_room_scoped_poll_end_state(&signed_end, &manifest(&[&author])).unwrap();
        assert!(matches!(
            verify_room_scoped_poll_end_state(&signed_end, &manifest(&[&other])),
            Err(CryptoError::SelectorMismatch)
        ));
        assert!(matches!(
            other.sign_room_scoped_poll_definition_state(definition(&author, &key)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
    }

    #[test]
    fn poll_seals_open_only_under_their_key_kind_and_clear_fields() {
        let key = ChannelEpochKey::try_from_bytes([7; 32]).unwrap();
        let author = device(5);
        let definition = definition(&author, &key);
        let opened = open_poll_definition(&key, &definition).unwrap();
        assert_eq!(
            decode_canonical_body::<PollDefinitionPayload>(&opened).unwrap(),
            definition_payload()
        );
        let wrong = ChannelEpochKey::try_from_bytes([8; 32]).unwrap();
        assert!(open_poll_definition(&wrong, &definition).is_err());
        for changed in [
            RoomScopedPollDefinitionStateUnsigned {
                channel_id: RoomChannelId::from_bytes([9; 32]),
                ..definition.clone()
            },
            RoomScopedPollDefinitionStateUnsigned {
                target_create_operation_id: RoomOperationId::from_bytes([9; 32]),
                ..definition.clone()
            },
            RoomScopedPollDefinitionStateUnsigned {
                author_account_id: AccountId::from_bytes([9; 32]),
                ..definition.clone()
            },
        ] {
            assert!(open_poll_definition(&key, &changed).is_err());
        }
        // A definition's seal never opens as a vote.
        let as_vote = RoomScopedPollVoteStateUnsigned {
            version: WireVersion::new(),
            room_id: VOTE_HEADER.room_id,
            channel_id: VOTE_HEADER.channel_id,
            target_create_operation_id: VOTE_HEADER.target_create_operation_id,
            voter_account_id: ACCOUNT,
            membership_operation_id: RoomOperationId::from_bytes([10; 32]),
            device_id: author.device_id(),
            device_generation: author.generation(),
            revision: 1,
            voted_at_ms: 4_000,
            sealed: hub_core::room_scoped_poll::SealedPollVote {
                nonce: definition.sealed.nonce,
                ciphertext: BoundedBytes::new(vec![0x5a; 32]).unwrap(),
            },
            ext: PollVoteStateExt::default(),
        };
        assert!(open_poll_vote(&key, &as_vote).is_err());

        let vote = vote(&author, &key, 1);
        let opened = open_poll_vote(&key, &vote).unwrap();
        assert_eq!(
            decode_canonical_body::<PollVotePayload>(&opened).unwrap(),
            vote_payload()
        );
        assert!(open_poll_vote(&wrong, &vote).is_err());
        let mut changed = vote.clone();
        changed.revision = 9;
        assert!(open_poll_vote(&key, &changed).is_err());
        let mut changed = vote;
        changed.voted_at_ms = 9_000;
        assert!(open_poll_vote(&key, &changed).is_err());
    }

    #[test]
    fn a_poll_definition_never_opens_as_a_reaction_set() {
        use hub_core::room_scoped_reaction::{RoomScopedReactionStateUnsigned, SealedReactionSet};
        let key = ChannelEpochKey::try_from_bytes([7; 32]).unwrap();
        let author = device(5);
        let definition = definition(&author, &key);
        let reaction = RoomScopedReactionStateUnsigned {
            version: WireVersion::new(),
            room_id: definition.room_id,
            channel_id: definition.channel_id,
            target_create_operation_id: definition.target_create_operation_id,
            reactor_account_id: definition.author_account_id,
            membership_operation_id: definition.membership_operation_id,
            device_id: definition.device_id,
            device_generation: definition.device_generation,
            revision: 1,
            sealed: SealedReactionSet {
                nonce: definition.sealed.nonce,
                ciphertext: BoundedBytes::new(vec![0x5a; 32]).unwrap(),
            },
            ext: Default::default(),
        };
        assert!(crate::open_reaction_set(&key, &reaction).is_err());
    }
}
