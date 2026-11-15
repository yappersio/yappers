//! Runtime preparation shared by desktop and CLI device pairing flows.

use crate::{HubApp, LocalDeviceNode, LocalDeviceRouteEnvelopeError, LocalHubCardError};
use hub_core::{
    bounded::LimitError,
    manifest_authority::ManifestAuthorityPage,
    pairing::{
        PairingApproverChallenge, PairingPreAuthorizationTranscript, PairingQrPayload,
        PairingShapeError,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{EndpointHintError, IrohEndpoint, IrohEndpointAddr, endpoint_addr_from_hints};
use hub_store::LocalIdentity;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPairingTranscript {
    transcript: PairingPreAuthorizationTranscript,
    destination: IrohEndpointAddr,
    authority_pages: Vec<ManifestAuthorityPage>,
}

impl PreparedPairingTranscript {
    #[must_use]
    pub const fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    #[must_use]
    pub fn destination(&self) -> IrohEndpointAddr {
        self.destination.clone()
    }

    #[must_use]
    pub fn authority_pages(&self) -> &[ManifestAuthorityPage] {
        &self.authority_pages
    }
}

impl HubApp {
    pub fn current_manifest_proof(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<hub_core::manifest::ManifestProofBytes, PairingRuntimeError> {
        self.current_manifest_authority(account_id)?
            .inline_manifest_proof()
            .cloned()
            .ok_or(PairingRuntimeError::InlineAuthorityUnavailable)
    }

    pub fn prepare_pairing_transcript<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        qr: &PairingQrPayload,
        now_ms: u64,
        entropy: &mut E,
    ) -> Result<PreparedPairingTranscript, PairingRuntimeError> {
        self.prepare_pairing_transcript_for_active_device(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            qr,
            now_ms,
            entropy,
        )
    }

    pub(crate) fn prepare_pairing_transcript_for_active_device<E: EntropySource>(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        qr: &PairingQrPayload,
        now_ms: u64,
        entropy: &mut E,
    ) -> Result<PreparedPairingTranscript, PairingRuntimeError> {
        qr.validate_offer_shape()?;
        if !matches!(qr.offer.mode, PairingMode::QR | PairingMode::INVITATION) {
            return Err(PairingRuntimeError::InvalidPairingMode);
        }
        if now_ms >= qr.offer.expires_at_ms {
            return Err(PairingRuntimeError::ExpiredOffer);
        }
        let minimum_selection_expires_at_ms = now_ms
            .checked_add(1)
            .ok_or(LocalDeviceRouteEnvelopeError::ExpiryOverflow)?;
        let approver_route = self.refresh_local_hub_card_route_through_for_active_device(
            identity,
            endpoint,
            device,
            now_ms,
            minimum_selection_expires_at_ms,
        )?;
        let authority = self.current_manifest_authority(identity.account_id())?;
        let approver = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == identity.device_id()
                    && entry.device_generation == identity.device_generation()
            })
            .ok_or(PairingRuntimeError::ApproverNotActive)?;
        if approver.signing_public_key != device.signing_key().public_key()
            || approver.encryption_public_key != device.encryption_key().public_key()
            || approver.iroh_endpoint_id != identity.iroh_endpoint_id()
            || endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes()
        {
            return Err(PairingRuntimeError::ApproverIdentityMismatch);
        }

        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let exchange = authority.for_pairing(device, qr.offer.session_id)?;
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: qr.offer.mode,
            session_id: qr.offer.session_id,
            requested_account_id: identity.account_id(),
            approver_endpoint_id: identity.iroh_endpoint_id(),
            approver_device_id: identity.device_id(),
            approver_device_generation: identity.device_generation(),
            approver_manifest_id: authority.manifest().manifest_id,
            approver_encryption_public_key: approver.encryption_public_key,
            approver_route: Some(approver_route),
            approver_nonce: PairingNonce::from_bytes(nonce),
            manifest_authority: exchange.carrier,
            ext: pairing_targets(self, identity.account_id()),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: qr.offer.clone(),
            challenge,
        };
        transcript.validate_shape()?;
        let destination = endpoint_addr_from_hints(
            transcript.offer.initiator_endpoint_id,
            &transcript.offer.direct_addresses,
            &transcript.offer.relay_urls,
        )?;
        Ok(PreparedPairingTranscript {
            transcript,
            destination,
            authority_pages: exchange.pages,
        })
    }
}

fn pairing_targets(
    app: &HubApp,
    account: hub_core::ids::AccountId,
) -> hub_core::pairing::PairingChallengeExtensions {
    let result = app.mailbox_catalog().and_then(|catalog| {
        crate::mailbox::pairing::challenge_extensions(app.store(), account, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
    });
    match result {
        Ok(ext) => ext,
        Err(error) => {
            let unsupported = matches!(
                error,
                hub_store::mailbox::MailboxError::Unsupported(_)
                    | hub_store::mailbox::MailboxError::Canonical(
                        hub_core::codec::CanonicalWireError::Unknown(_)
                    )
            );
            tracing::warn!(
                unsupported,
                "pairing mailbox targets unavailable; store enrollment remains pending"
            );
            Default::default()
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRuntimeError {
    #[error("pairing offer is expired")]
    ExpiredOffer,
    #[error("pairing offer mode does not match the code's origin")]
    InvalidPairingMode,
    #[error("pairing offer is for another invitation")]
    InvitationSessionMismatch,
    #[error("local approver device is not active in the current manifest")]
    ApproverNotActive,
    #[error("local approver keys or endpoint do not match the current manifest")]
    ApproverIdentityMismatch,
    #[error("current manifest authority requires bounded pages")]
    InlineAuthorityUnavailable,
    #[error(transparent)]
    PairingShape(#[from] PairingShapeError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Authority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    LocalBinding(#[from] LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
}
