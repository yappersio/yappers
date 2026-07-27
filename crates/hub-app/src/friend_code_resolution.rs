use hub_core::{
    friend_code::FriendCode,
    friend_invite::FriendInvite,
    ids::{AccountId, MailboxRequestId},
    mailbox::MailboxResolveRequest,
    wire::{MailboxOutcome, WireVersion},
};
use hub_crypto::{EntropyError, EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, MailboxClient, MailboxClientError};

use crate::{DefaultMailboxRoute, HubApp, ImportHubCardError, ImportedHubCard, LocalDeviceNode};

#[derive(Clone, Debug)]
pub struct ResolvedFriendCode {
    imported: ImportedHubCard,
}

impl ResolvedFriendCode {
    #[must_use]
    pub const fn imported(&self) -> &ImportedHubCard {
        &self.imported
    }
}

pub async fn resolve_friend_code(
    app: &HubApp,
    node: &LocalDeviceNode,
    mailbox: &DefaultMailboxRoute,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    resolve_friend_code_on_endpoint(
        app,
        node.endpoint(),
        mailbox,
        node.identity().account_id(),
        code,
    )
    .await
}

pub(crate) async fn resolve_friend_code_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    mailbox: &DefaultMailboxRoute,
    local_account: AccountId,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    let mut request_id = [0_u8; 16];
    OsEntropy.fill(&mut request_id)?;
    let result = MailboxClient::new()
        .resolve(
            endpoint,
            mailbox.destination(),
            MailboxRequestId::from_bytes(request_id),
            &MailboxResolveRequest {
                version: WireVersion::new(),
                friend_submission_secret: code.secret(),
            },
        )
        .await?;
    match result.response.outcome {
        MailboxOutcome::FOUND => {}
        MailboxOutcome::NOT_FOUND => return Err(FriendCodeResolutionError::NotFound),
        outcome => return Err(FriendCodeResolutionError::ResolverRejected(outcome)),
    }
    let card = result
        .card
        .as_deref()
        .ok_or(FriendCodeResolutionError::InvalidResolverResponse)?;
    if card.unsigned.friend_submission_secret != code.secret()
        || result.response.manifest_proof.as_ref() != card.unsigned.inline_manifest_proof.as_ref()
    {
        return Err(FriendCodeResolutionError::InvalidResolverResponse);
    }
    if local_account == card.unsigned.account_id {
        return Err(FriendCodeResolutionError::SelfCode);
    }
    let imported = if card.unsigned.inline_manifest_proof.is_some() {
        app.import_inline_contact_hub_card(local_account, card)?
    } else {
        app.import_hub_card_via_bootstrap(endpoint, card)
            .await
            .map_err(FriendCodeResolutionError::bootstrap_import)?
    };
    Ok(ResolvedFriendCode { imported })
}

pub(crate) async fn import_friend_invite_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    local_account: AccountId,
    invite: &FriendInvite,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    let card = invite.card();
    if local_account == card.unsigned.account_id {
        return Err(FriendCodeResolutionError::SelfCode);
    }
    let imported = if card.unsigned.inline_manifest_proof.is_some() {
        app.import_inline_contact_hub_card(local_account, card)?
    } else {
        app.import_hub_card_via_bootstrap(endpoint, card)
            .await
            .map_err(FriendCodeResolutionError::bootstrap_import)?
    };
    Ok(ResolvedFriendCode { imported })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendCodeResolutionError {
    #[error("friend code was not found")]
    NotFound,
    #[error("mailbox resolver returned outcome {0:?}")]
    ResolverRejected(MailboxOutcome),
    #[error("mailbox resolver response does not match the requested friend code")]
    InvalidResolverResponse,
    #[error("cannot add your own friend code")]
    SelfCode,
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Network(#[from] MailboxClientError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Import(#[from] ImportHubCardError),
    #[error("proofless HubCard governance bootstrap failed: {0}")]
    BootstrapImport(Box<crate::HubCardBootstrapImportError>),
}

impl FriendCodeResolutionError {
    fn bootstrap_import(error: crate::HubCardBootstrapImportError) -> Self {
        Self::BootstrapImport(Box::new(error))
    }
}
