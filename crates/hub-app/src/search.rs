//! Local profile projection, cache ingestion, and accepted-contact search.

use hub_core::{
    ids::AccountId,
    manifest::DeviceManifest,
    profile_card::{ProfileCard, ProfileCardUnsigned},
    wire::WireVersion,
};
use hub_crypto::verify_profile_card;
use hub_store::{LocalIdentity, ProfileCachePutOutcome, ProfileCacheSnapshot};
use hub_viewbase::{ManifestCatalog, ValidatedManifest};

use crate::{HubApp, LocalDeviceNode, rebuild::load_governance};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthoredProfileCard {
    pub card: ProfileCard,
    pub cache_outcome: ProfileCachePutOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownProfile {
    pub account_id: AccountId,
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub small_avatar: Option<Vec<u8>>,
    pub profile_revision: u64,
    pub cached_at_ms: u64,
}

pub struct ProfileSearchUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> ProfileSearchUseCases<'app> {
    #[must_use]
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn author_local_profile_card(
        &self,
        node: &LocalDeviceNode,
        now_ms: u64,
    ) -> Result<AuthoredProfileCard, ProfileSearchError> {
        let identity = require_local_identity(self.app, node.identity().account_id())?;
        if node.identity() != identity {
            return Err(ProfileSearchError::LocalIdentityMismatch);
        }
        let checkpoint = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(identity.account_id())?
            .ok_or(ProfileSearchError::AccountViewUnavailable)?;
        let profile = checkpoint
            .snapshot
            .id_body
            .profile
            .ok_or(ProfileSearchError::ProfileUnavailable)?;
        let manifest = checkpoint.snapshot.id_body.manifest;
        let unsigned = ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: identity.account_id(),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: identity.device_id(),
            signer_device_generation: identity.device_generation(),
            signer_public_key: node.signing_device().signing_key().public_key(),
            profile_revision: profile.revision,
            display_name: profile.display_name,
            about: profile.about,
            status: profile.status,
            small_avatar: profile.small_avatar,
            issued_at_ms: now_ms,
        };
        let card = node.signing_device().sign_profile_card(unsigned)?;
        let validated = validate_local_manifest(self.app, &manifest)?;
        let verified = verify_profile_card(&card, validated.manifest())?;
        let cache_outcome = self.app.store().profile_cache().put(
            identity.account_id(),
            &validated,
            &verified,
            now_ms,
        )?;
        Ok(AuthoredProfileCard {
            card,
            cache_outcome,
        })
    }

    pub fn cache_peer_profile_card(
        &self,
        local_account: AccountId,
        card: &ProfileCard,
        cached_at_ms: u64,
    ) -> Result<ProfileCachePutOutcome, ProfileSearchError> {
        require_local_identity(self.app, local_account)?;
        if card.unsigned.account_id == local_account {
            return Err(ProfileSearchError::PeerAccountRequired);
        }
        let route = self
            .app
            .store()
            .hub_cards()
            .current(card.unsigned.account_id)?
            .ok_or(ProfileSearchError::PeerRouteUnavailable)?;
        if route.manifest().manifest_id != card.unsigned.manifest_id
            || route.manifest().id_body.generation != card.unsigned.manifest_generation
        {
            return Err(ProfileSearchError::StalePeerManifest);
        }
        let governance = self
            .app
            .store()
            .peer_governance()
            .snapshot(local_account, card.unsigned.account_id)?
            .ok_or(ProfileSearchError::PeerGovernanceUnavailable)?;
        let validated = validate_manifest(route.manifest(), &governance.operations)?;
        let verified = verify_profile_card(card, validated.manifest())?;
        self.app
            .store()
            .profile_cache()
            .put(local_account, &validated, &verified, cached_at_ms)
            .map_err(Into::into)
    }

    pub fn search(
        &self,
        local_account: AccountId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<KnownProfile>, ProfileSearchError> {
        require_local_identity(self.app, local_account)?;
        Ok(self
            .app
            .store()
            .profile_cache()
            .search(local_account, query, limit)?
            .into_iter()
            .map(known_profile)
            .collect())
    }
}

fn require_local_identity(
    app: &HubApp,
    local_account: AccountId,
) -> Result<LocalIdentity, ProfileSearchError> {
    let identity = app
        .store()
        .local_identity()?
        .ok_or(ProfileSearchError::LocalIdentityUnavailable)?;
    if identity.account_id() != local_account {
        return Err(ProfileSearchError::LocalIdentityMismatch);
    }
    Ok(identity)
}

fn validate_local_manifest(
    app: &HubApp,
    manifest: &DeviceManifest,
) -> Result<ValidatedManifest, ProfileSearchError> {
    let loaded = load_governance(app.store(), manifest.id_body.account_id)?;
    if loaded.frontier.as_slice() != manifest.id_body.governance_heads.as_slice() {
        return Err(ProfileSearchError::StaleLocalManifest);
    }
    validate_manifest(manifest, &loaded.operations)
}

fn validate_manifest(
    manifest: &DeviceManifest,
    governance: &[hub_core::governance::RootGovernanceEnvelope],
) -> Result<ValidatedManifest, ProfileSearchError> {
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(manifest, governance)?;
    catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(ProfileSearchError::ManifestNotValidated)
}

fn known_profile(snapshot: ProfileCacheSnapshot) -> KnownProfile {
    let card = snapshot.card();
    KnownProfile {
        account_id: card.unsigned.account_id,
        display_name: card.unsigned.display_name.as_str().to_owned(),
        about: card
            .unsigned
            .about
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        status: card
            .unsigned
            .status
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        small_avatar: card
            .unsigned
            .small_avatar
            .as_ref()
            .map(|value| value.as_slice().to_vec()),
        profile_revision: card.unsigned.profile_revision,
        cached_at_ms: snapshot.cached_at_ms(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileSearchError {
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    ProfileCache(#[from] hub_store::ProfileCacheStoreError),
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("local identity does not match the requested account/device")]
    LocalIdentityMismatch,
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("current account profile is unavailable")]
    ProfileUnavailable,
    #[error("peer profile ingestion requires a different account")]
    PeerAccountRequired,
    #[error("peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("peer governance evidence is unavailable")]
    PeerGovernanceUnavailable,
    #[error("peer profile is signed by a stale manifest")]
    StalePeerManifest,
    #[error("local profile manifest is stale")]
    StaleLocalManifest,
    #[error("profile manifest could not be validated")]
    ManifestNotValidated,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_requires_installed_local_identity() {
        let temp = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(temp.path())).unwrap();

        assert!(matches!(
            app.profile_search()
                .search(AccountId::from_bytes([1; 32]), "ada", 10),
            Err(ProfileSearchError::LocalIdentityUnavailable)
        ));
    }
}
