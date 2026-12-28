//! Current lookup and invitations share root-verified discovery and complete
//! latest authority acquisition. A live card is never a mailbox capability.
use crate::{
    HubApp, ImportHubCardError, ImportedHubCard, LocalDeviceNode, ResolvedShortCode,
    ShortCodeUseError,
};
use hub_core::{friend_code::FriendCode, friend_invite::FriendInvite, ids::AccountId};
use hub_net::{
    IrohEndpoint,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use hub_store::HubCardStoreError;
use std::sync::Arc;

/// How many times a direct card import reads and prepares again after another
/// write changed the card between its prepare and commit.
const DIRECT_IMPORT_ATTEMPTS: usize = 5;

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
            retry_prepared_import(|| app.import_hub_card(&card))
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

/// Reads and prepares again when another write changed the card before its
/// prepared import committed, at most [`DIRECT_IMPORT_ATTEMPTS`] times.
fn retry_prepared_import<T>(
    mut import: impl FnMut() -> Result<T, ImportHubCardError>,
) -> Result<T, ImportHubCardError> {
    let mut attempts = 1;
    loop {
        match import() {
            Err(ImportHubCardError::Store(HubCardStoreError::PreparedStateChanged))
                if attempts < DIRECT_IMPORT_ATTEMPTS =>
            {
                attempts += 1;
            }
            result => return result,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prepared_import_retries_five_times_after_a_concurrent_change() {
        let mut attempts = 0;
        let result = retry_prepared_import(|| {
            attempts += 1;
            if attempts < DIRECT_IMPORT_ATTEMPTS {
                Err(ImportHubCardError::Store(
                    HubCardStoreError::PreparedStateChanged,
                ))
            } else {
                Ok(attempts)
            }
        });
        assert_eq!(result.unwrap(), DIRECT_IMPORT_ATTEMPTS);
        assert_eq!(attempts, DIRECT_IMPORT_ATTEMPTS);

        let mut attempts = 0;
        let result = retry_prepared_import::<()>(|| {
            attempts += 1;
            Err(ImportHubCardError::Store(
                HubCardStoreError::PreparedStateChanged,
            ))
        });
        assert!(matches!(
            result,
            Err(ImportHubCardError::Store(
                HubCardStoreError::PreparedStateChanged
            ))
        ));
        assert_eq!(attempts, DIRECT_IMPORT_ATTEMPTS, "no more than five tries");
    }

    #[test]
    fn a_prepared_import_does_not_retry_another_error() {
        let mut attempts = 0;
        let result = retry_prepared_import::<()>(|| {
            attempts += 1;
            Err(ImportHubCardError::Store(
                HubCardStoreError::AuthorityMismatch,
            ))
        });
        assert!(matches!(
            result,
            Err(ImportHubCardError::Store(
                HubCardStoreError::AuthorityMismatch
            ))
        ));
        assert_eq!(attempts, 1);
    }
}
