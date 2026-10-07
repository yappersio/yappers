//! Local profile projection, cache ingestion, and accepted-contact search.

use std::collections::BTreeSet;

use hub_core::{
    ids::AccountId,
    manifest::DeviceManifest,
    profile_card::{ProfileCard, ProfileCardExt, ProfileCardUnsigned},
    wire::{ContactState, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_profile_card};
use hub_store::{LocalIdentity, ProfileCachePutOutcome, ProfileCacheSnapshot};
use hub_viewbase::{ManifestCatalog, ValidatedManifest};

use crate::{HubApp, rebuild::load_governance};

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
    /// Hash photo bytes are loaded on demand by the existing avatar loader.
    pub small_avatar_ref: Option<hub_core::profile_avatar::ProfileAvatarBlobRef>,
    /// C25: the built-in backdrop key the profile names as its banner.
    pub banner: Option<String>,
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

    /// Signs the local account's current profile as `device`, the local
    /// device, and caches the card as the account's own; plan slice S47a's
    /// profile publication sends it to every accepted contact.
    pub fn author_local_profile_card(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<AuthoredProfileCard, ProfileSearchError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileSearchError::LocalIdentityUnavailable)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(ProfileSearchError::LocalIdentityMismatch);
        }
        let checkpoint = self.app.current_account_view(identity.account_id())?;
        let profile = checkpoint
            .snapshot
            .id_body
            .profile
            .ok_or(ProfileSearchError::ProfileUnavailable)?;
        let banner = self
            .app
            .profile_banner(identity.account_id(), profile.operation_id)?
            .ok_or(ProfileSearchError::ProfileUnavailable)?;
        let manifest = checkpoint.snapshot.id_body.manifest;
        let selected_reference = self
            .app
            .profile_avatar_reference_for_operation(identity.account_id(), profile.operation_id)?
            .ok_or(ProfileSearchError::ProfileUnavailable)?;
        let small_avatar_ref = match selected_reference {
            Some(reference) => Some(reference),
            None => profile
                .small_avatar
                .as_ref()
                .map(|avatar| {
                    crate::profile_photo::store_photo(self.app, identity.account_id(), avatar)
                })
                .transpose()?,
        };
        let unsigned = ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: identity.account_id(),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: identity.device_id(),
            signer_device_generation: identity.device_generation(),
            signer_public_key: device.signing_key().public_key(),
            profile_revision: profile.revision,
            display_name: profile.display_name,
            about: profile.about,
            status: profile.status,
            small_avatar: None,
            issued_at_ms: now_ms,
            ext: ProfileCardExt {
                banner,
                small_avatar_ref,
                ..ProfileCardExt::default()
            },
        };
        let card = device.sign_profile_card(unsigned)?;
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
        require_accepted_contact(self.app, local_account, card.unsigned.account_id)?;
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
        let visible_accounts = current_visible_profile_accounts(self.app, local_account)?;
        self.app
            .store()
            .profile_cache()
            .search(local_account, query, limit)?
            .into_iter()
            .filter(|snapshot| visible_accounts.contains(&snapshot.card().unsigned.account_id))
            .map(known_profile)
            .collect()
    }
}

fn current_visible_profile_accounts(
    app: &HubApp,
    local_account: AccountId,
) -> Result<BTreeSet<AccountId>, ProfileSearchError> {
    let checkpoint = app.current_account_view(local_account)?;
    Ok(visible_profile_accounts(
        local_account,
        checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .map(|contact| (contact.peer_account, contact.state)),
    ))
}

fn visible_profile_accounts(
    local_account: AccountId,
    contacts: impl IntoIterator<Item = (AccountId, ContactState)>,
) -> BTreeSet<AccountId> {
    let mut visible = BTreeSet::from([local_account]);
    visible.extend(
        contacts.into_iter().filter_map(|(account_id, state)| {
            (state == ContactState::ACCEPTED).then_some(account_id)
        }),
    );
    visible
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), ProfileSearchError> {
    let checkpoint = app.current_account_view(local_account)?;
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| {
            contact.peer_account == peer_account && contact.state == ContactState::ACCEPTED
        });
    if accepted {
        Ok(())
    } else {
        Err(ProfileSearchError::ContactNotAccepted)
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

fn known_profile(snapshot: ProfileCacheSnapshot) -> Result<KnownProfile, ProfileSearchError> {
    let card = snapshot.card();
    Ok(KnownProfile {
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
        small_avatar_ref: card.unsigned.ext.small_avatar_ref,
        banner: card
            .unsigned
            .ext
            .banner
            .as_ref()
            .map(|key| key.as_str().to_owned()),
        profile_revision: card.unsigned.profile_revision,
        cached_at_ms: snapshot.cached_at_ms(),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileSearchError {
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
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
    #[error(transparent)]
    Avatar(#[from] crate::ProfileAvatarError),
    #[error(transparent)]
    Photo(#[from] crate::profile_photo::ProfilePhotoError),
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("local identity does not match the requested account/device")]
    LocalIdentityMismatch,
    #[error("current account profile is unavailable")]
    ProfileUnavailable,
    #[error("peer profile ingestion requires a different account")]
    PeerAccountRequired,
    #[error("peer profile ingestion requires an Accepted contact")]
    ContactNotAccepted,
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
    use std::sync::Arc;

    use hub_core::{
        codec::encode_canonical_body,
        domain::{ProfileDisplayName, ProfileSmallAvatar, ProfileText},
        friend::FriendDisplayName,
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::{DirectAddresses, ManifestProofBytes, RelayUrls},
        wire::FriendSubmissionSecret,
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
        RootSigningKey, VaultPassword, VaultRecord,
    };
    use hub_net::FriendControlBody;
    use hub_store::InitialIdentity;
    use hub_viewbase::validate_complete_governance;
    use tempfile::TempDir;

    use crate::FriendRequestIngress;

    const ALICE_WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const BOB_WORDS: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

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

    #[tokio::test]
    async fn pending_contact_cannot_cache_full_peer_profile_card_and_projects_preview_only() {
        let friendship = pending_friendship().await;
        let peer_profile =
            peer_profile_card(&friendship, "Alice", "private about", "busy", &[9, 8, 7]);

        let error = friendship
            .receiver_app
            .profile_search()
            .cache_peer_profile_card(friendship.receiver_account, &peer_profile.card, 3_000)
            .unwrap_err();

        assert!(matches!(error, ProfileSearchError::ContactNotAccepted));
        assert!(
            friendship
                .receiver_app
                .store()
                .profile_cache()
                .get(friendship.receiver_account, friendship.sender_account)
                .unwrap()
                .is_none()
        );

        let projection = friendship
            .receiver_app
            .project_account(friendship.receiver_account, 3_100)
            .unwrap();
        let contact = projection
            .contacts
            .iter()
            .find(|contact| contact.account_id == friendship.sender_account)
            .expect("pending contact");
        assert_eq!(contact.state, crate::AccountContactState::Pending);
        assert_eq!(contact.request_id, Some(friendship.request_id));
        let preview = contact.profile.as_ref().expect("request preview");
        assert_eq!(preview.display_name, "Request Preview");
        assert_eq!(preview.about, None);
        assert_eq!(preview.status, None);
        assert!(!preview.has_avatar);
        assert_eq!(preview.revision, None);
    }

    #[tokio::test]
    async fn accepted_contact_can_cache_full_peer_profile_card() {
        let friendship = pending_friendship().await;
        accept_pending_friendship(&friendship).await;
        let peer_profile =
            peer_profile_card(&friendship, "Alice", "private about", "busy", &[9, 8, 7]);

        let outcome = friendship
            .receiver_app
            .profile_search()
            .cache_peer_profile_card(friendship.receiver_account, &peer_profile.card, 3_000)
            .unwrap();

        assert_eq!(outcome, ProfileCachePutOutcome::Inserted);
        let cached = friendship
            .receiver_app
            .profile_search()
            .search(friendship.receiver_account, "alice", 10)
            .unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].account_id, friendship.sender_account);
        assert_eq!(cached[0].display_name, "Alice");
        assert_eq!(cached[0].about.as_deref(), Some("private about"));
        assert_eq!(cached[0].status.as_deref(), Some("busy"));
        assert_eq!(cached[0].small_avatar.as_deref(), Some(&[9, 8, 7][..]));

        let projection = friendship
            .receiver_app
            .project_account(friendship.receiver_account, 3_100)
            .unwrap();
        let contact = projection
            .contacts
            .iter()
            .find(|contact| contact.account_id == friendship.sender_account)
            .expect("accepted contact");
        assert_eq!(contact.state, crate::AccountContactState::Accepted);
        let profile = contact.profile.as_ref().expect("cached full profile");
        assert_eq!(profile.display_name, "Alice");
        assert_eq!(profile.about.as_deref(), Some("private about"));
        assert_eq!(profile.status.as_deref(), Some("busy"));
        assert!(profile.has_avatar);
        assert_eq!(profile.revision, Some(peer_profile.revision));
    }

    #[tokio::test]
    async fn search_returns_photo_reference_without_materializing_present_blob_bytes() {
        let friendship = pending_friendship().await;
        accept_pending_friendship(&friendship).await;
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8; 4], data: &[u8]| {
            bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(data);
            bytes.extend_from_slice(&[0; 4]);
        };
        let mut header = 1_u32.to_be_bytes().to_vec();
        header.extend_from_slice(&1_u32.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"IDAT", &[0x78; 8]);
        chunk(b"IEND", &[]);
        let photo = ProfileSmallAvatar::new(bytes).unwrap();
        let reference = crate::profile_photo::store_photo(
            &friendship.receiver_app,
            friendship.sender_account,
            &photo,
        )
        .unwrap();
        let mut unsigned = peer_profile_card(&friendship, "Alice", "about", "busy", &[9, 8, 7])
            .card
            .unsigned;
        unsigned.small_avatar = None;
        unsigned.ext.small_avatar_ref = Some(reference);
        let card = friendship
            .sender_device
            .sign_profile_card(unsigned)
            .unwrap();
        friendship
            .receiver_app
            .profile_search()
            .cache_peer_profile_card(friendship.receiver_account, &card, 3_000)
            .unwrap();
        for _ in 0..3 {
            let found = friendship
                .receiver_app
                .profile_search()
                .search(friendship.receiver_account, "alice", 10)
                .unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].small_avatar_ref, Some(reference));
            assert_eq!(found[0].small_avatar, None);
        }
        assert_eq!(
            crate::profile_photo::read_photo(
                &friendship.receiver_app,
                friendship.sender_account,
                &reference
            )
            .unwrap(),
            Some(photo)
        );
    }

    #[tokio::test]
    async fn cached_profile_is_not_searchable_after_accepted_contact_is_blocked() {
        let friendship = pending_friendship().await;
        accept_pending_friendship(&friendship).await;
        let peer_profile =
            peer_profile_card(&friendship, "Alice", "private about", "busy", &[9, 8, 7]);
        friendship
            .receiver_app
            .profile_search()
            .cache_peer_profile_card(friendship.receiver_account, &peer_profile.card, 3_000)
            .unwrap();

        assert_eq!(
            friendship
                .receiver_app
                .profile_search()
                .search(friendship.receiver_account, "alice", 10)
                .unwrap()
                .len(),
            1
        );

        friendship
            .receiver_app
            .friend_private_decisions()
            .block(
                &friendship.receiver_device,
                friendship.sender_account,
                3_100,
            )
            .unwrap();

        assert!(
            !current_visible_profile_accounts(
                &friendship.receiver_app,
                friendship.receiver_account,
            )
            .unwrap()
            .contains(&friendship.sender_account)
        );
        assert!(
            friendship
                .receiver_app
                .profile_search()
                .search(friendship.receiver_account, "alice", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            friendship
                .receiver_app
                .store()
                .profile_cache()
                .get(friendship.receiver_account, friendship.sender_account)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn profile_visibility_rejects_accepted_to_ignored_contact() {
        let local_account = AccountId::from_bytes([1; 32]);
        let peer_account = AccountId::from_bytes([2; 32]);

        assert!(
            visible_profile_accounts(local_account, [(peer_account, ContactState::ACCEPTED)],)
                .contains(&peer_account)
        );
        assert!(
            !visible_profile_accounts(local_account, [(peer_account, ContactState::IGNORED)],)
                .contains(&peer_account)
        );
    }

    struct PendingFriendship {
        _sender_directory: TempDir,
        _receiver_directory: TempDir,
        receiver_app: Arc<HubApp>,
        receiver_account: AccountId,
        receiver_device: Arc<hub_crypto::DeviceKeyBundle>,
        receiver_authority: crate::CurrentManifestAuthority,
        receiver_card: hub_core::hub_card::HubCard,
        sender_account: AccountId,
        sender_device: Arc<hub_crypto::DeviceKeyBundle>,
        sender_authority: crate::CurrentManifestAuthority,
        request_id: hub_core::ids::FriendRequestId,
    }

    struct PeerProfile {
        card: ProfileCard,
        revision: u64,
    }

    fn finalized_authority(
        carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
        plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
    ) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
        let mut sequence =
            hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
        plan.for_each_page(|page| sequence.accept_page(page).unwrap())
            .unwrap();
        sequence.accept_eof().unwrap();
        sequence.finalize().unwrap()
    }

    async fn pending_friendship() -> PendingFriendship {
        let sender = local_account(ALICE_WORDS, "sender-profile-privacy", 11).await;
        let receiver = local_account(BOB_WORDS, "receiver-profile-privacy", 41).await;

        let authored = sender
            .app
            .friend_authoring()
            .request(
                &*sender.device,
                sender.authority.clone(),
                &sender.card,
                &receiver.card,
                FriendDisplayName::new("Request Preview".to_owned()).unwrap(),
                None,
                1_200,
                &mut PatternEntropy(90),
            )
            .unwrap();
        let ingress = FriendRequestIngress::new_with_authority(
            Arc::clone(&receiver.app),
            Arc::clone(&receiver.device),
            receiver.authority.clone(),
        )
        .unwrap();
        let authority = finalized_authority(&authored.request.authority, &authored.authority_plan);
        ingress
            .receive_from_mailbox_with_finalized_authority(
                FriendControlBody::Request(authored.request),
                &authority,
            )
            .unwrap();

        PendingFriendship {
            _sender_directory: sender._directory,
            _receiver_directory: receiver._directory,
            receiver_app: receiver.app,
            receiver_account: receiver.account_id,
            receiver_device: receiver.device,
            receiver_authority: receiver.authority,
            receiver_card: receiver.card,
            sender_account: sender.account_id,
            sender_device: sender.device,
            sender_authority: sender.authority,
            request_id: authored.request_id,
        }
    }

    fn trust_peer_authority(
        app: &HubApp,
        local_account: AccountId,
        peer_authority: &crate::CurrentManifestAuthority,
    ) {
        app.store()
            .peer_governance()
            .merge_verified_closure(
                local_account,
                peer_authority.manifest().id_body.account_id,
                peer_authority.operations(),
            )
            .unwrap();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(peer_authority.manifest(), peer_authority.operations())
            .unwrap();
        app.persist_validated_manifest(&catalog, peer_authority.manifest().manifest_id)
            .unwrap();
    }

    async fn accept_pending_friendship(friendship: &PendingFriendship) {
        trust_peer_authority(
            &friendship.receiver_app,
            friendship.receiver_account,
            &friendship.sender_authority,
        );
        let accepted = friendship
            .receiver_app
            .friend_authoring()
            .accept(
                &*friendship.receiver_device,
                friendship.receiver_authority.clone(),
                &friendship.receiver_card,
                friendship.sender_account,
                friendship.request_id,
                1_500,
                &mut PatternEntropy(110),
            )
            .unwrap();
        let _ = accepted;
        friendship
            .receiver_app
            .rebuild_account_view(friendship.receiver_account)
            .unwrap();
    }

    fn peer_profile_card(
        friendship: &PendingFriendship,
        display_name: &str,
        about: &str,
        status: &str,
        avatar: &[u8],
    ) -> PeerProfile {
        let revision = 1;
        let card = friendship
            .sender_device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: friendship.sender_account,
                manifest_id: friendship.sender_authority.manifest().manifest_id,
                manifest_generation: friendship.sender_authority.manifest().id_body.generation,
                signer_device_id: friendship.sender_device.device_id(),
                signer_device_generation: friendship.sender_device.generation(),
                signer_public_key: friendship.sender_device.signing_key().public_key(),
                profile_revision: revision,
                display_name: ProfileDisplayName::new(display_name.to_owned()).unwrap(),
                about: Some(ProfileText::new(about.to_owned()).unwrap()),
                status: Some(ProfileText::new(status.to_owned()).unwrap()),
                small_avatar: Some(ProfileSmallAvatar::new(avatar.to_vec()).unwrap()),
                issued_at_ms: 2_500,
                ext: ProfileCardExt::default(),
            })
            .unwrap();
        PeerProfile { card, revision }
    }

    struct LocalAccount {
        _directory: TempDir,
        app: Arc<HubApp>,
        account_id: AccountId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        authority: crate::CurrentManifestAuthority,
        card: hub_core::hub_card::HubCard,
    }

    async fn local_account(words: &str, password_text: &str, mailbox_marker: u8) -> LocalAccount {
        let fixture = AccountFixture::new(words, mailbox_marker);
        let temp = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
        install_initial_account(&app, &fixture, password_text, mailbox_marker);
        let account_id = fixture.root.account_id();
        let device = Arc::new(fixture.device);
        let authority = app.current_manifest_authority(account_id).unwrap();
        let card = hub_card(account_id, &device, &authority, mailbox_marker);
        app.install_local_hub_card(&card, 1_000).unwrap();
        LocalAccount {
            _directory: temp,
            app,
            account_id,
            device,
            authority,
            card,
        }
    }

    fn hub_card(
        account_id: AccountId,
        device: &hub_crypto::DeviceKeyBundle,
        authority: &crate::CurrentManifestAuthority,
        marker: u8,
    ) -> hub_core::hub_card::HubCard {
        let proof = ManifestProofBytes::new(
            encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: authority.manifest().clone(),
                governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                    authority.operations().to_vec(),
                )
                .unwrap(),
                checkpoint: None,
            })
            .unwrap(),
        )
        .unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(7); 32]);
        let endpoint_id = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
                .public()
                .as_bytes(),
        );
        device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id,
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: authority.manifest().id_body.active_devices.as_slice()[0]
                    .iroh_endpoint_id,
                route: None,
                manifest_id: authority.manifest().manifest_id,
                manifest_generation: authority.manifest().id_body.generation,
                inline_manifest_proof: Some(proof),
                mailbox_service_endpoint_id: endpoint_id,
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap()
    }

    struct AccountFixture {
        root: RootSigningKey,
        device: DeviceKeyBundle,
        authorization: hub_core::governance::RootGovernanceEnvelope,
        endpoint_secret: IrohEndpointSecret,
    }

    impl AccountFixture {
        fn new(words: &str, marker: u8) -> Self {
            let root = AccountMnemonic::import(words).unwrap();
            let root = root.derive_root_signing_key().unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
            let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(9); 32]);
            let endpoint_id = IrohEndpointId::from_bytes(
                *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
                    .public()
                    .as_bytes(),
            );
            let authorization = root
                .authorize_device(
                    &device,
                    endpoint_id,
                    MailboxInboxId::from_bytes([marker; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            Self {
                root,
                device,
                authorization,
                endpoint_secret,
            }
        }
    }

    fn install_initial_account(
        app: &HubApp,
        account: &AccountFixture,
        password_text: &str,
        marker: u8,
    ) {
        let words = if account.root.account_id()
            == AccountMnemonic::import(ALICE_WORDS)
                .unwrap()
                .derive_root_signing_key()
                .unwrap()
                .account_id()
        {
            ALICE_WORDS
        } else {
            BOB_WORDS
        };
        let mnemonic = AccountMnemonic::import(words).unwrap();
        let password = VaultPassword::new(password_text);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(marker + 1))
                .unwrap();
        let device_vault = VaultRecord::seal_device_password(
            account.root.account_id(),
            &account.device,
            &account.endpoint_secret,
            &password,
            &mut PatternEntropy(marker + 2),
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, account.authorization.clone())
                    .unwrap(),
            )
            .unwrap();
        let governance = validate_complete_governance(
            account.root.account_id(),
            std::slice::from_ref(&account.authorization),
        )
        .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&account.authorization))
            .unwrap();
        app.persist_validated_manifest(&catalog, manifest.manifest_id)
            .unwrap();
        app.rebuild_account_view(account.root.account_id()).unwrap();
    }
}
