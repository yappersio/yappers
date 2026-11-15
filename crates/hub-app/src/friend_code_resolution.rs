//! Current lookup and invitations share root-verified discovery and complete
//! latest authority acquisition. A live card is never a mailbox capability.
use crate::{HubApp, ImportedHubCard, LocalDeviceNode, ResolvedShortCode, ShortCodeUseError};
use hub_core::{friend_code::FriendCode, friend_invite::FriendInvite, ids::AccountId};
use hub_net::{
    IrohEndpoint,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use std::sync::Arc;

/// Complete verified live card imported from the account's current authority record.
#[derive(Clone, Debug)]
pub struct ResolvedFriendCode {
    imported: ImportedHubCard,
}
impl ResolvedFriendCode {
    /// Signature- and governance-verified card; discovery alone never produces this value.
    #[must_use]
    pub const fn imported(&self) -> &ImportedHubCard {
        &self.imported
    }
}

/// Resolves a permanent reference using the existing lookup registry, then imports
/// complete latest authority in a bounded foreground opportunity.
pub async fn resolve_friend_code(
    app: &HubApp,
    node: &LocalDeviceNode,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    resolve_friend_code_on_endpoint(app, node.endpoint(), node.identity().account_id(), code).await
}

pub(crate) async fn resolve_friend_code_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    local: AccountId,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    let registry: Arc<dyn ShortCodeRegistry> = match app.short_codes().chosen_registry() {
        Some(registry) => registry,
        None => Arc::new(
            PkarrShortCodeRegistry::new(endpoint).map_err(|_| ShortCodeUseError::Unreachable)?,
        ),
    };
    // `resolve` corrects the local time by the message clock itself.
    let now = hub_core::time::unix_now_ms_saturating();
    let resolved = app
        .short_codes()
        .resolve(registry.as_ref(), &code.encode(), now)
        .await?;
    let ResolvedShortCode::FriendInvite { invite, .. } = resolved else {
        return Err(ShortCodeUseError::TicketMalformed.into());
    };
    import_friend_invite_on_endpoint(app, endpoint, local, &invite).await
}

/// Verifies full public discovery and imports the peer's complete latest authority.
/// Uses the caller's existing endpoint and bounded account acquisition; it grants no consent.
pub async fn import_friend_invite_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    local: AccountId,
    invite: &FriendInvite,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    if invite
        .discovery()
        .map_err(|_| ShortCodeUseError::TicketMalformed)?
        .account_id
        == local
    {
        return Err(FriendCodeResolutionError::SelfCode);
    }
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    let discovery = invite
        .discovery()
        .map_err(|_| ShortCodeUseError::TicketMalformed)?;
    if let Some(bytes) = &discovery.ext.direct_card {
        // A foreground friend action waits for a busy record lane instead of refusing it:
        // the same bounded wait the mailbox discovery path makes below.
        let _admission = app
            .mailbox_acquisition
            .enter_until(
                local,
                discovery.account_id,
                tokio::time::Instant::now() + crate::mailbox::fetch::MAX_FETCH_TIME,
            )
            .await
            .map_err(|error| FriendCodeResolutionError::Authority(Box::new(error.into())))?;
        let card =
            hub_core::codec::decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())
                .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let imported = if card.unsigned.inline_manifest_proof.is_some() {
            app.import_hub_card(&card)
                .map_err(FriendCodeResolutionError::DirectImport)?
        } else {
            tokio::time::timeout(
                crate::mailbox::fetch::MAX_FETCH_TIME,
                app.import_hub_card_via_bootstrap(endpoint, &card),
            )
            .await
            .map_err(|_| ShortCodeUseError::Unreachable)?
            .map_err(FriendCodeResolutionError::DirectBootstrap)?
        };
        let exact = hub_core::codec::CanonicalBytes::from_value(&discovery)
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        app.store()
            .mailbox()
            .cache_request_discovery(local, &exact, |_| None)
            .map_err(|error| FriendCodeResolutionError::Authority(Box::new(error.into())))?;
        return Ok(ResolvedFriendCode { imported });
    }
    let catalog = app
        .mailbox_catalog()
        .map_err(|error| FriendCodeResolutionError::Authority(Box::new(error.into())))?;
    let context = crate::mailbox::discovery::DiscoveryContext {
        store: Arc::clone(&app.store),
        catalog: &catalog,
        acquisition: &app.mailbox_acquisition,
        resources: &app.mailbox_resources,
    };
    let peer = invite
        .discovery()
        .map_err(|_| ShortCodeUseError::TicketMalformed)?
        .account_id;
    let before = app.store().peer_account_authority_stamp(local, peer).ok();
    let (verified, outcome) =
        crate::mailbox::discovery::import(context, endpoint, local, invite, now)
            .await
            .map_err(|error| FriendCodeResolutionError::Authority(Box::new(error)))?;
    let peer = verified.card().unsigned.account_id;
    app.notify_scoped_peer_authority_changed(local, peer, before);
    app.notify_network_route_peer_changed(local, peer);
    Ok(ResolvedFriendCode {
        imported: ImportedHubCard::new(verified, outcome),
    })
}

/// Lookup and complete authority failures remain distinct from accepted friendship.
#[derive(Debug, thiserror::Error)]
pub enum FriendCodeResolutionError {
    /// Live card failed the existing complete inline-governance import.
    #[error(transparent)]
    DirectImport(crate::ImportHubCardError),
    /// Live card's bounded public governance exchange failed.
    #[error(transparent)]
    DirectBootstrap(crate::HubCardBootstrapImportError),
    /// No record was published under the lookup identity.
    #[error("friend code was not found")]
    NotFound,
    /// A caller tried to use its own account's discovery.
    #[error("cannot add your own friend code")]
    SelfCode,
    /// Existing lookup registry could not open or authenticate the current ticket.
    #[error(transparent)]
    Lookup(ShortCodeUseError),
    /// Complete current authority is pending, unavailable or invalid.
    #[error(transparent)]
    Authority(Box<crate::mailbox::discovery::DiscoveryImportError>),
}
impl From<ShortCodeUseError> for FriendCodeResolutionError {
    fn from(error: ShortCodeUseError) -> Self {
        match error {
            ShortCodeUseError::NotFound => Self::NotFound,
            error => Self::Lookup(error),
        }
    }
}
