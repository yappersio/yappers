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
        // The new device stamps its offer at its own clock plus the code's life; an expiry
        // further ahead than that plus the allowed skew means the two clocks disagree.
        if qr.offer.expires_at_ms
            > now_ms
                .saturating_add(hub_core::limits::PAIRING_SESSION_CONTROL_TTL_MS)
                .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            return Err(PairingRuntimeError::ClockSkew);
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
    #[error("pairing offer expiry is beyond the allowed clock skew")]
    ClockSkew,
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

#[cfg(all(test, windows))]
mod clock_tests {
    use std::sync::Arc;

    use hub_core::limits::{ALLOWED_CLOCK_SKEW_MS, PAIRING_SESSION_CONTROL_TTL_MS};
    use hub_crypto::OsEntropy;
    use hub_net::EndpointMode;

    use super::PairingRuntimeError;
    use crate::{HubApp, InitialVaultProtector, PendingDevicePairing};

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
        abandon abandon abandon about";

    /// UX-3: the approver tells a stale code from clocks that disagree. An offer past its
    /// expiry is `ExpiredOffer`; one stamped further ahead than its life plus the allowed skew
    /// is `ClockSkew`; one inside the skew is accepted.
    #[tokio::test]
    async fn the_approver_tells_an_expired_code_from_a_skewed_clock() {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr =
            hub_core::pairing_code::decode_pairing_qr(pending.pairing_code().unwrap()).unwrap();
        let node = approver
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let expires = qr.offer.expires_at_ms;
        let prepare =
            |now_ms: u64| approver.prepare_pairing_transcript(&node, &qr, now_ms, &mut OsEntropy);
        assert!(matches!(
            prepare(expires),
            Err(PairingRuntimeError::ExpiredOffer)
        ));
        let behind = expires - PAIRING_SESSION_CONTROL_TTL_MS - ALLOWED_CLOCK_SKEW_MS - 1;
        assert!(matches!(
            prepare(behind),
            Err(PairingRuntimeError::ClockSkew)
        ));
        assert!(prepare(behind + 2).is_ok());
        node.endpoint().close().await;
        drop(pending);
    }
}
