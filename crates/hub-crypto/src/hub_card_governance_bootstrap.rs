//! Root-verified cryptographic evidence for public Hub Card bootstrap.

use std::fmt;

use hub_core::{
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        AssembledHubCardGovernanceBootstrap, HubCardGovernanceBootstrapAnchor,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapRequest,
        assemble_hub_card_governance_bootstrap_pages,
    },
};

use crate::{CryptoError, governance::verify_governance_operation_crypto};

/// Root-verified public bootstrap evidence. This token grants no manifest or device authority.
///
/// Callers must deterministically reduce [`Self::assembled`] with normal governance rules before
/// using any manifest, device, endpoint, or mailbox authority from this exchange.
#[derive(Clone)]
pub struct CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
    card: HubCard,
    request: HubCardGovernanceBootstrapRequest,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
    assembled: AssembledHubCardGovernanceBootstrap,
}

impl CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
    #[must_use]
    pub fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub fn request(&self) -> &HubCardGovernanceBootstrapRequest {
        &self.request
    }

    #[must_use]
    pub fn anchor(&self) -> &HubCardGovernanceBootstrapAnchor {
        &self.anchor
    }

    #[must_use]
    pub fn pages(&self) -> &[HubCardGovernanceBootstrapPage] {
        &self.pages
    }

    /// Exact root-verified closure that must be reduced by an authority orchestrator.
    #[must_use]
    pub fn assembled(&self) -> &AssembledHubCardGovernanceBootstrap {
        &self.assembled
    }
}

impl fmt::Debug for CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence")
            .field("account_id", &self.anchor.unsigned.account_id)
            .field("manifest_id", &self.anchor.unsigned.target_manifest_id)
            .field("anchor_id", &self.anchor.anchor_id)
            .field("page_count", &self.pages.len())
            .field("operation_count", &self.assembled.envelopes.len())
            .field("authority_granted", &false)
            .finish()
    }
}

/// Assembles exact candidate-bound evidence, then verifies every root governance operation.
///
/// Anchor, page, responder, and Hub Card signatures remain untrusted until a caller reduces the
/// closure and verifies those signatures against the exact resulting manifest.
pub fn verify_hub_card_governance_bootstrap_evidence(
    card: &HubCard,
    request: &HubCardGovernanceBootstrapRequest,
    anchor: &HubCardGovernanceBootstrapAnchor,
    pages: &[HubCardGovernanceBootstrapPage],
) -> Result<CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence, CryptoError> {
    let assembled = assemble_hub_card_governance_bootstrap_pages(card, request, anchor, pages)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    for operation in assembled.envelopes.as_slice() {
        verify_governance_operation_crypto(anchor.unsigned.account_id, operation)?;
    }
    Ok(
        CryptographicallyVerifiedHubCardGovernanceBootstrapEvidence {
            card: card.clone(),
            request: request.clone(),
            anchor: anchor.clone(),
            pages: pages.to_vec(),
            assembled,
        },
    )
}
