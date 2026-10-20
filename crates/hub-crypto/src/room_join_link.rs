//! Join link keys (6e E1): the per-link Ed25519 key a link carries, the
//! possession proof a requester signs with it, and the device-local sealed
//! copy of a link's seed that lets its creating device show the link again.
//!
//! The seed never enters a signed record: the link's record carries its
//! public key alone, so members learn no link's secret. The device that
//! created a link keeps the seed sealed to its own encryption key, bound to
//! the owner account, room, link and device, so a copy moved to any other
//! selector does not open.

use std::fmt;

use hub_core::{
    codec::decode_canonical_body,
    domains::SignatureDomain,
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceSigner},
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    room_join_link::{
        RoomJoinLinkPossession, RoomJoinLinkRequestStatement, SignedRoomJoinLinkRequest,
        SignedRoomJoinLinkRequestExt,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, GovernanceActionKind},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{SigningSecret, unwrap_key_with_info, wrap_key_with_info},
};

/// HPKE info of a sealed link seed.
const LOCAL_LINK_KEY_INFO: &[u8] = b"hub.local-room-link-key.v1";
/// Domain of a sealed link seed's associated data.
const LOCAL_LINK_KEY_AAD: &[u8] = b"hub.local-room-link-key-aad.v1";

/// One join link's key (see the module doc). Its `Debug` shows only the
/// public key.
pub struct RoomJoinLinkKey(SigningSecret);

impl RoomJoinLinkKey {
    /// A fresh random link key.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut seed[..])?;
        Ok(Self::from_seed(seed))
    }

    /// The link key `seed` makes, as [`Self::seed`] returned it.
    #[must_use]
    pub fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningSecret::from_seed(seed))
    }

    /// The seed the link's text carries.
    #[must_use]
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        self.0.seed_bytes()
    }

    /// The key the link's record names.
    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }

    /// Proves possession of this key for one session: the signature a join
    /// request carries.
    pub fn prove(
        &self,
        possession: &RoomJoinLinkPossession,
    ) -> Result<Ed25519Signature, CryptoError> {
        possession
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        crate::signing::sign_canonical(&self.0, SignatureDomain::RoomJoinLinkPossession, possession)
    }
}

impl Clone for RoomJoinLinkKey {
    fn clone(&self) -> Self {
        Self::from_seed(self.seed())
    }
}

impl PartialEq for RoomJoinLinkKey {
    fn eq(&self, other: &Self) -> bool {
        self.public_key() == other.public_key()
    }
}

impl Eq for RoomJoinLinkKey {}

impl fmt::Debug for RoomJoinLinkKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomJoinLinkKey")
            .field("public_key", &self.public_key())
            .finish_non_exhaustive()
    }
}

/// Checks that `signature` is `link_key`'s over `possession`. Whether the key
/// is a live link's of the room, and the possession this session's, are the
/// caller's checks.
pub fn verify_join_link_possession(
    link_key: Ed25519PublicKey,
    possession: &RoomJoinLinkPossession,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    possession
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        link_key,
        SignatureDomain::RoomJoinLinkPossession,
        possession,
        signature,
    )
}

/// TH-36: signs `statement` -- a join-link request -- with `device`, which
/// `device_authorization` authorizes, and carries that authorization with it, and
/// `device_activation`, the device's own activation a pairing authorization needs.
/// Refused when the statement names another device, the authorization names another
/// key, account or device, or the activation is another key's.
pub fn sign_join_link_request(
    device: &DeviceKeyBundle,
    statement: RoomJoinLinkRequestStatement,
    device_authorization: GovernanceEnvelope,
    device_activation: Option<GovernanceEnvelope>,
) -> Result<SignedRoomJoinLinkRequest, CryptoError> {
    if statement.device_id != device.device_id()
        || statement.device_generation != device.generation()
        || authorized_device(&device_authorization)?.signing_public_key
            != device.signing_key().public_key()
        || device_activation.as_ref().is_some_and(|activation| {
            activation.signer
                != GovernanceSigner::Device {
                    signing_public_key: device.signing_key().public_key(),
                }
        })
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    statement
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request = SignedRoomJoinLinkRequest {
        device_signature: device.sign_join_link_request_statement(&statement)?,
        statement,
        device_authorization,
        ext: SignedRoomJoinLinkRequestExt {
            device_activation,
            ..SignedRoomJoinLinkRequestExt::default()
        },
    };
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(request)
}

/// TH-36: checks a join-link request on its own, as any device holding
/// `invite` may: its shape, the requester account's root signature on the
/// device's authorization (the account id is the root key), that device's
/// signature over the statement, and for a pairing authorization (schema 2)
/// that device's own signature on its activation: a paired device is pending,
/// no member of its account, until it activated itself. Any other schema is
/// refused. Returns the authorized device. Whether the device is still active,
/// and the statement's room, link and time, are the caller's checks.
pub fn verify_join_link_request(
    request: &SignedRoomJoinLinkRequest,
) -> Result<DeviceAuthorizedPayload, CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let account_id = request.statement.requester_account_id;
    crate::signing::verify_root_governance(account_id, &request.device_authorization)?;
    let device = authorized_device(&request.device_authorization)?;
    crate::signing::verify_canonical(
        device.signing_public_key,
        SignatureDomain::RoomJoinLinkRequest,
        &request.statement,
        request.device_signature,
    )?;
    match request
        .device_authorization
        .unsigned
        .id_body
        .action_schema_version
    {
        1 => {}
        2 => {
            // The shape bound the activation to this authorization and device.
            let activation = request
                .ext
                .device_activation
                .as_ref()
                .ok_or(CryptoError::InvalidProtocolBody)?;
            if activation.signer
                != (GovernanceSigner::Device {
                    signing_public_key: device.signing_public_key,
                })
            {
                return Err(CryptoError::SigningIdentityMismatch);
            }
            crate::signing::verify_device_activation_signature(account_id, activation)?;
        }
        _ => return Err(CryptoError::InvalidProtocolBody),
    }
    Ok(device)
}

fn authorized_device(
    authorization: &GovernanceEnvelope,
) -> Result<DeviceAuthorizedPayload, CryptoError> {
    if authorization.unsigned.id_body.action_kind != GovernanceActionKind::AUTHORIZE {
        return Err(CryptoError::InvalidProtocolBody);
    }
    decode_canonical_body(authorization.unsigned.id_body.action_payload.as_slice())
        .map_err(|_| CryptoError::InvalidProtocolBody)
}

/// What a sealed link seed is bound to: the account and device that keep
/// it, and the room and link it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomJoinLinkSealScope {
    pub owner: AccountId,
    pub room_id: RoomId,
    pub link_operation_id: RoomOperationId,
    pub link_key: Ed25519PublicKey,
}

/// A link seed sealed to one device's own encryption key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RoomJoinLinkSeal {
    pub encapsulated_key: [u8; 32],
    pub ciphertext: [u8; 48],
}

impl fmt::Debug for RoomJoinLinkSeal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomJoinLinkSeal([REDACTED])")
    }
}

/// Seals `key`'s seed to `device` for `scope` (see the module doc).
pub fn seal_join_link_key(
    device: &DeviceKeyBundle,
    scope: &RoomJoinLinkSealScope,
    key: &RoomJoinLinkKey,
    entropy: &mut impl EntropySource,
) -> Result<RoomJoinLinkSeal, CryptoError> {
    if key.public_key() != scope.link_key {
        return Err(CryptoError::SelectorMismatch);
    }
    let aad = seal_aad(device.device_id(), device.generation(), scope);
    let (encapsulated_key, ciphertext) = wrap_key_with_info(
        device.encryption_key().public_key(),
        &key.seed(),
        LOCAL_LINK_KEY_INFO,
        &aad,
        entropy,
    )?;
    Ok(RoomJoinLinkSeal {
        encapsulated_key,
        ciphertext,
    })
}

/// Opens a seed [`seal_join_link_key`] sealed for `scope` on `device`; the
/// key it makes must be the one `scope` names.
pub fn open_join_link_key(
    device: &DeviceKeyBundle,
    scope: &RoomJoinLinkSealScope,
    seal: &RoomJoinLinkSeal,
) -> Result<RoomJoinLinkKey, CryptoError> {
    let aad = seal_aad(device.device_id(), device.generation(), scope);
    let seed = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        &seal.encapsulated_key,
        &seal.ciphertext,
        LOCAL_LINK_KEY_INFO,
        &aad,
    )?;
    let key = RoomJoinLinkKey::from_seed(seed);
    if key.public_key() != scope.link_key {
        return Err(CryptoError::SelectorMismatch);
    }
    Ok(key)
}

fn seal_aad(device_id: DeviceId, generation: u32, scope: &RoomJoinLinkSealScope) -> Vec<u8> {
    let mut aad = Vec::with_capacity(LOCAL_LINK_KEY_AAD.len() + 32 * 5 + 4);
    aad.extend_from_slice(LOCAL_LINK_KEY_AAD);
    aad.extend_from_slice(scope.owner.as_bytes());
    aad.extend_from_slice(scope.room_id.as_bytes());
    aad.extend_from_slice(scope.link_operation_id.as_bytes());
    aad.extend_from_slice(scope.link_key.as_bytes());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, RoomId, RoomOperationId},
        room_join_link::RoomJoinLinkPossession,
        wire::{RoomScopedSessionTranscriptDigest, WireVersion},
    };

    use super::*;
    use crate::{EntropyError, EntropySource};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
            for byte in output {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    fn device(byte: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(byte)).unwrap()
    }

    fn possession(digest: u8) -> RoomJoinLinkPossession {
        RoomJoinLinkPossession {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            link_operation_id: RoomOperationId::from_bytes([2; 32]),
            transcript_digest: RoomScopedSessionTranscriptDigest::from_bytes([digest; 32]),
        }
    }

    #[test]
    fn a_possession_proof_verifies_for_its_session_and_link_key_only() {
        let key = RoomJoinLinkKey::generate(&mut FixedEntropy(9)).unwrap();
        let signature = key.prove(&possession(3)).unwrap();
        assert!(verify_join_link_possession(key.public_key(), &possession(3), signature).is_ok());
        // Another session's transcript, the same link.
        assert!(verify_join_link_possession(key.public_key(), &possession(4), signature).is_err());
        let other = RoomJoinLinkKey::generate(&mut FixedEntropy(77)).unwrap();
        assert!(
            verify_join_link_possession(other.public_key(), &possession(3), signature).is_err()
        );
        // Another link of the same key.
        let mut moved = possession(3);
        moved.link_operation_id = RoomOperationId::from_bytes([5; 32]);
        assert!(verify_join_link_possession(key.public_key(), &moved, signature).is_err());
        assert_eq!(RoomJoinLinkKey::from_seed(key.seed()), key);
        assert!(!format!("{key:?}").contains(&format!("{:?}", &key.seed()[..])));
    }

    /// TH-36: the root's authorization of `device`, as its account's
    /// governance holds it.
    fn authorization(root: &crate::RootSigningKey, device: &DeviceKeyBundle) -> GovernanceEnvelope {
        root.authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes([4; 32]),
                mailbox_inbox_id: hub_core::ids::MailboxInboxId::from_bytes([5; 32]),
            },
            hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap()
    }

    fn statement(account: AccountId, device: &DeviceKeyBundle) -> RoomJoinLinkRequestStatement {
        RoomJoinLinkRequestStatement {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            requester_account_id: account,
            device_id: device.device_id(),
            device_generation: device.generation(),
            link_operation_id: RoomOperationId::from_bytes([2; 32]),
            requested_at_ms: 1_000,
            display_name: None,
            note: None,
        }
    }

    /// TH-36: a join-link request verifies as its requester's device signed
    /// it under its root's authorization, and not once its statement, its
    /// account or its authorization is changed.
    #[test]
    fn a_join_link_request_verifies_only_as_its_requester_signed_it() {
        let root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([31; 32]));
        let account = root.account_id();
        let signer = device(41);
        let request = sign_join_link_request(
            &signer,
            statement(account, &signer),
            authorization(&root, &signer),
            None,
        )
        .unwrap();
        let verified = verify_join_link_request(&request).unwrap();
        assert_eq!(verified.device_id, signer.device_id());

        let mut later = request.clone();
        later.statement.requested_at_ms += 1;
        assert!(verify_join_link_request(&later).is_err());

        // A device another root authorized cannot speak for this account.
        let other_root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([32; 32]));
        let mut foreign = request.clone();
        foreign.device_authorization = authorization(&other_root, &signer);
        assert!(verify_join_link_request(&foreign).is_err());

        // A device signs only for itself, under its own authorization.
        let other = device(42);
        assert!(matches!(
            sign_join_link_request(
                &other,
                statement(account, &signer),
                authorization(&root, &signer),
                None,
            ),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(matches!(
            sign_join_link_request(
                &signer,
                statement(account, &signer),
                authorization(&root, &other),
                None,
            ),
            Err(CryptoError::SigningIdentityMismatch)
        ));
    }

    /// TH-36: the root's pairing authorization (schema 2) of `device`: pending until the
    /// device activates itself.
    fn pending_authorization(
        root: &crate::RootSigningKey,
        device: &DeviceKeyBundle,
    ) -> GovernanceEnvelope {
        root.authorize_pending_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes([4; 32]),
                mailbox_inbox_id: hub_core::ids::MailboxInboxId::from_bytes([5; 32]),
            },
            hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap()
    }

    /// The device's own activation of `authorization`, parented on it.
    fn activation(
        device: &DeviceKeyBundle,
        account: AccountId,
        authorization: &GovernanceEnvelope,
    ) -> GovernanceEnvelope {
        device
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: account,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    authorization_op_id: authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                        [6; 32],
                    ),
                },
                hub_core::governance::GovernanceRefs::new(vec![
                    authorization.unsigned.governance_op_id,
                ])
                .unwrap(),
                1,
            )
            .unwrap()
    }

    /// TH-36: a paired device is pending until it activates itself: its root's pairing
    /// authorization alone never makes its join-link request verify; with the device's own
    /// activation of that authorization it does, and with any other activation it does not.
    #[test]
    fn a_pending_authorization_alone_never_verifies() {
        let root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([31; 32]));
        let account = root.account_id();
        let signer = device(43);
        let pending = pending_authorization(&root, &signer);
        assert!(matches!(
            sign_join_link_request(&signer, statement(account, &signer), pending.clone(), None),
            Err(CryptoError::InvalidProtocolBody)
        ));

        let activated = activation(&signer, account, &pending);
        let request = sign_join_link_request(
            &signer,
            statement(account, &signer),
            pending.clone(),
            Some(activated.clone()),
        )
        .unwrap();
        assert_eq!(
            verify_join_link_request(&request).unwrap().device_id,
            signer.device_id()
        );

        // Stripped of its activation, the same request is a pending device's.
        let mut stripped = request.clone();
        stripped.ext.device_activation = None;
        assert!(verify_join_link_request(&stripped).is_err());

        // Another device's key cannot activate this one.
        let other = device(44);
        assert!(matches!(
            sign_join_link_request(
                &signer,
                statement(account, &signer),
                pending.clone(),
                Some(activation(&other, account, &pending)),
            ),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let mut forged = request.clone();
        forged.ext.device_activation = Some(activation(&other, account, &pending));
        assert!(verify_join_link_request(&forged).is_err());

        // An activation of another authorization does not bind this one.
        let mut elsewhere = request.clone();
        elsewhere.ext.device_activation =
            Some(activation(&signer, account, &authorization(&root, &signer)));
        assert!(verify_join_link_request(&elsewhere).is_err());

        // A tampered activation signature never verifies.
        let mut tampered = request;
        let mut activation = tampered.ext.device_activation.take().unwrap();
        let mut signature = *activation.signature.as_bytes();
        signature[0] ^= 1;
        activation.signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
        tampered.ext.device_activation = Some(activation);
        assert!(verify_join_link_request(&tampered).is_err());

        // A directly owned device (schema 1) carries no activation.
        assert!(
            sign_join_link_request(
                &signer,
                statement(account, &signer),
                authorization(&root, &signer),
                Some(activated),
            )
            .is_err()
        );
    }

    #[test]
    fn a_sealed_link_seed_opens_only_for_its_device_and_scope() {
        let owner_device = device(11);
        let key = RoomJoinLinkKey::generate(&mut FixedEntropy(21)).unwrap();
        let scope = RoomJoinLinkSealScope {
            owner: AccountId::from_bytes([7; 32]),
            room_id: RoomId::from_bytes([1; 32]),
            link_operation_id: RoomOperationId::from_bytes([2; 32]),
            link_key: key.public_key(),
        };
        let seal = seal_join_link_key(&owner_device, &scope, &key, &mut FixedEntropy(31)).unwrap();
        assert_eq!(
            open_join_link_key(&owner_device, &scope, &seal).unwrap(),
            key
        );

        assert!(open_join_link_key(&device(41), &scope, &seal).is_err());
        for moved in [
            RoomJoinLinkSealScope {
                owner: AccountId::from_bytes([8; 32]),
                ..scope
            },
            RoomJoinLinkSealScope {
                room_id: RoomId::from_bytes([9; 32]),
                ..scope
            },
            RoomJoinLinkSealScope {
                link_operation_id: RoomOperationId::from_bytes([3; 32]),
                ..scope
            },
        ] {
            assert!(open_join_link_key(&owner_device, &moved, &seal).is_err());
        }
        let stranger = RoomJoinLinkKey::generate(&mut FixedEntropy(51)).unwrap();
        assert_eq!(
            seal_join_link_key(&owner_device, &scope, &stranger, &mut FixedEntropy(61)),
            Err(CryptoError::SelectorMismatch)
        );
    }
}
