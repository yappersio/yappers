//! Immutable small-avatar blobs, retained by account and BLAKE3 hash.

use std::{
    fmt,
    io::{Read, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use hub_core::{
    domain::ProfileSmallAvatar,
    ids::{AccountId, CiphertextBlobHash, IrohEndpointId},
    limits::PROFILE_SMALL_AVATAR_BYTES,
    profile_avatar::{ProfileAvatarBlobRef, inspect_small_avatar},
    wire::ContactState,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, endpoint_addr_from_device_route};
use tokio::sync::Semaphore;

use crate::HubApp;

pub(crate) const PROFILE_PHOTO_ALPN: &[u8] = b"/hub/profile-photo/1";
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15);
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_BYTES: usize = 104;

#[cfg(test)]
type BeforePhotoSendHook = Box<dyn FnOnce() + Send>;
#[cfg(test)]
fn before_send_hooks()
-> &'static std::sync::Mutex<std::collections::BTreeMap<AccountId, BeforePhotoSendHook>> {
    static HOOKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<AccountId, BeforePhotoSendHook>>,
    > = std::sync::OnceLock::new();
    HOOKS.get_or_init(Default::default)
}

#[derive(Debug, thiserror::Error)]
pub enum ProfilePhotoError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("profile photo is invalid or does not match its hash and length")]
    Invalid,
    #[error("profile photo participant is not currently authorized")]
    Unauthorized,
    #[error("profile photo authority is unavailable: {0}")]
    Authority(String),
    #[error("profile photo transport failed")]
    Transport,
}

fn hex(bytes: &[u8; 32]) -> String {
    blake3::Hash::from(*bytes).to_hex().to_string()
}

fn photo_path(app: &HubApp, account: AccountId, reference: &ProfileAvatarBlobRef) -> PathBuf {
    app.data_dir()
        .join("profile-photos")
        .join(hex(account.as_bytes()))
        .join(hex(reference.hash.as_bytes()))
}

fn verify(reference: &ProfileAvatarBlobRef, encoded: &[u8]) -> Result<(), ProfilePhotoError> {
    if reference.bytes == 0
        || reference.bytes > PROFILE_SMALL_AVATAR_BYTES as u64
        || reference.bytes != encoded.len() as u64
        || blake3::hash(encoded).as_bytes() != reference.hash.as_bytes()
        || inspect_small_avatar(encoded).is_err()
    {
        return Err(ProfilePhotoError::Invalid);
    }
    Ok(())
}

/// Persists the complete verified photo before a profile operation may name it.
/// Each account's immutable hash namespace also records which historical photos it owns.
pub(crate) fn store_photo(
    app: &HubApp,
    account: AccountId,
    avatar: &ProfileSmallAvatar,
) -> Result<ProfileAvatarBlobRef, ProfilePhotoError> {
    let reference = ProfileAvatarBlobRef {
        hash: CiphertextBlobHash::from_bytes(*blake3::hash(avatar.as_slice()).as_bytes()),
        bytes: avatar.as_slice().len() as u64,
    };
    verify(&reference, avatar.as_slice())?;
    if read_photo(app, account, &reference)?.is_some() {
        return Ok(reference);
    }
    let path = photo_path(app, account, &reference);
    let directory = path.parent().ok_or(ProfilePhotoError::Invalid)?;
    std::fs::create_dir_all(directory)?;
    let mut random = [0_u8; 32];
    OsEntropy
        .fill(&mut random)
        .map_err(|_| ProfilePhotoError::Invalid)?;
    let staging_path = directory.join(format!(
        "{}.staging-{}",
        hex(reference.hash.as_bytes()),
        hex(&random)
    ));
    let mut staging = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging_path)?;
    staging.write_all(avatar.as_slice())?;
    staging.sync_all()?;
    // Publish an exclusive directory entry only after all bytes reached durable storage.
    // Keep staging links on both success and failure; no historical photo is deleted.
    match std::fs::hard_link(&staging_path, &path) {
        Ok(()) => staging.sync_all()?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A concurrent writer may have published the same hash. Trust only verified bytes.
            read_photo(app, account, &reference)?.ok_or(ProfilePhotoError::Invalid)?;
        }
        Err(error) => return Err(error.into()),
    }
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    Ok(reference)
}

pub(crate) fn read_photo(
    app: &HubApp,
    account: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
    reference
        .validate_shape()
        .map_err(|_| ProfilePhotoError::Invalid)?;
    if reference.bytes == 0 || reference.bytes > PROFILE_SMALL_AVATAR_BYTES as u64 {
        return Err(ProfilePhotoError::Invalid);
    }
    let path = photo_path(app, account, reference);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.len() != reference.bytes {
        return Err(ProfilePhotoError::Invalid);
    }
    let mut encoded = Vec::with_capacity(reference.bytes as usize);
    std::fs::File::open(path)?
        .take(reference.bytes + 1)
        .read_to_end(&mut encoded)?;
    verify(reference, &encoded)?;
    ProfileSmallAvatar::new(encoded)
        .map(Some)
        .map_err(|_| ProfilePhotoError::Invalid)
}

fn state_error(error: impl fmt::Display) -> ProfilePhotoError {
    ProfilePhotoError::Authority(error.to_string())
}

/// Authorizes both the provider's own device and the requester's authenticated endpoint.
fn authorize(
    app: &HubApp,
    owner: AccountId,
    provider: IrohEndpointId,
    requester: AccountId,
    remote: IrohEndpointId,
) -> Result<(), ProfilePhotoError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(state_error)?
        .ok_or(ProfilePhotoError::Unauthorized)?;
    if identity.account_id() != owner || identity.iroh_endpoint_id() != provider {
        return Err(ProfilePhotoError::Unauthorized);
    }
    let authority = app.current_manifest_authority(owner).map_err(state_error)?;
    let manifest = authority.manifest();
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
                && entry.iroh_endpoint_id == provider
        })
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    if requester == owner {
        if manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.iroh_endpoint_id == remote)
        {
            return Ok(());
        }
        return Err(ProfilePhotoError::Unauthorized);
    }
    require_friend(app, owner, requester)?;
    let (snapshot, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(owner, requester)
        .map_err(state_error)?;
    let snapshot = snapshot.ok_or(ProfilePhotoError::Unauthorized)?;
    let manifest = guard
        .current_manifest()
        .ok_or(ProfilePhotoError::Unauthorized)?;
    if snapshot.frontier.refresh_required
        || manifest.id_body.account_id != requester
        || !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.iroh_endpoint_id == remote)
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    Ok(())
}

fn require_friend(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ProfilePhotoError> {
    if app
        .account_block(local, peer)
        .map_err(state_error)?
        .is_some()
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    let view = app.current_account_view(local).map_err(state_error)?;
    if !view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| contact.peer_account == peer && contact.state == ContactState::ACCEPTED)
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    Ok(())
}

fn provider_address(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    provider: IrohEndpointId,
) -> Result<hub_net::IrohEndpointAddr, ProfilePhotoError> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(state_error)?
        .as_millis();
    let now_ms = u64::try_from(now_ms).map_err(state_error)?;
    let route = if owner == local {
        let current = app.current_manifest_authority(local).map_err(state_error)?;
        let entry = current
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.iroh_endpoint_id == provider)
            .ok_or(ProfilePhotoError::Unauthorized)?;
        let authority = current
            .governance()
            .authority_snapshot()
            .map_err(state_error)?;
        app.store()
            .device_routes()
            .selected_for_dial(
                &authority,
                hub_store::DeviceRouteSelector {
                    account_id: owner,
                    device_id: entry.device_id,
                    device_generation: entry.device_generation,
                },
                now_ms,
            )
            .ok()
            .map(|selected| selected.route().clone())
    } else {
        let (snapshot, guard) = app
            .store()
            .peer_governance()
            .snapshot_with_guard(local, owner)
            .map_err(state_error)?;
        if snapshot
            .ok_or(ProfilePhotoError::Unauthorized)?
            .frontier
            .refresh_required
        {
            return Err(ProfilePhotoError::Unauthorized);
        }
        let manifest = guard
            .current_manifest()
            .ok_or(ProfilePhotoError::Unauthorized)?;
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.iroh_endpoint_id == provider)
            .ok_or(ProfilePhotoError::Unauthorized)?;
        let card = app
            .store()
            .hub_cards()
            .current(owner)
            .map_err(state_error)?;
        card.filter(|card| card.manifest_id() == manifest.manifest_id)
            .and_then(|card| {
                card.device_routes()
                    .iter()
                    .chain(
                        card.cards()
                            .iter()
                            .filter_map(|card| card.unsigned.route.as_ref()),
                    )
                    .filter(|route| {
                        route.unsigned.device_id == entry.device_id
                            && route.unsigned.device_generation == entry.device_generation
                            && route.unsigned.expires_at_ms > now_ms
                    })
                    .max_by_key(|route| route.unsigned.route_generation)
                    .cloned()
            })
    };
    endpoint_addr_from_device_route(provider, route.as_ref())
        .map_err(|_| ProfilePhotoError::Transport)
}

pub(crate) struct ProfilePhotoHandler {
    app: Arc<HubApp>,
    owner: AccountId,
    provider: IrohEndpointId,
    capacity: Arc<Semaphore>,
}

impl fmt::Debug for ProfilePhotoHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfilePhotoHandler")
            .finish_non_exhaustive()
    }
}

impl ProfilePhotoHandler {
    pub(crate) fn new(app: Arc<HubApp>, owner: AccountId, provider: IrohEndpointId) -> Self {
        Self {
            app,
            owner,
            provider,
            capacity: Arc::new(Semaphore::new(8)),
        }
    }

    async fn serve(
        &self,
        connection: &iroh::endpoint::Connection,
    ) -> Result<(), ProfilePhotoError> {
        let (mut send, mut receive) = connection
            .accept_bi()
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        let request = receive
            .read_to_end(REQUEST_BYTES)
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        if request.len() != REQUEST_BYTES {
            return Err(ProfilePhotoError::Invalid);
        }
        let owner = AccountId::from_bytes(
            request[..32]
                .try_into()
                .map_err(|_| ProfilePhotoError::Invalid)?,
        );
        let requester = AccountId::from_bytes(
            request[32..64]
                .try_into()
                .map_err(|_| ProfilePhotoError::Invalid)?,
        );
        let reference = ProfileAvatarBlobRef {
            hash: CiphertextBlobHash::from_bytes(
                request[64..96]
                    .try_into()
                    .map_err(|_| ProfilePhotoError::Invalid)?,
            ),
            bytes: u64::from_le_bytes(
                request[96..]
                    .try_into()
                    .map_err(|_| ProfilePhotoError::Invalid)?,
            ),
        };
        if owner != self.owner {
            return Err(ProfilePhotoError::Unauthorized);
        }
        let remote = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        authorize(&self.app, owner, self.provider, requester, remote)?;
        let photo = read_photo(&self.app, owner, &reference)?;
        #[cfg(test)]
        {
            let hook = before_send_hooks().lock().unwrap().remove(&owner);
            if let Some(hook) = hook {
                hook();
            }
        }
        authorize(&self.app, owner, self.provider, requester, remote)?;
        match photo {
            Some(photo) => {
                send.write_all(&[1])
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
                send.write_all(photo.as_slice())
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
            }
            None => send
                .write_all(&[0])
                .await
                .map_err(|_| ProfilePhotoError::Transport)?,
        }
        send.finish().map_err(|_| ProfilePhotoError::Transport)?;
        let _ = send.stopped().await;
        Ok(())
    }
}

impl iroh::protocol::ProtocolHandler for ProfilePhotoHandler {
    async fn accept(
        &self,
        connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        let Ok(_permit) = self.capacity.try_acquire() else {
            connection.close(1_u8.into(), b"photo capacity");
            return Ok(());
        };
        if !matches!(
            tokio::time::timeout(TRANSFER_TIMEOUT, self.serve(&connection)).await,
            Ok(Ok(()))
        ) {
            connection.close(1_u8.into(), b"photo unavailable");
        }
        Ok(())
    }
}

/// Fetches only a signed profile's exact hash and length, keeping verified bytes across restart.
/// Peers that do not support this optional protocol simply leave the photo unavailable.
pub async fn fetch_profile_photo(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    owner: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(state_error)?
        .ok_or(ProfilePhotoError::Unauthorized)?;
    let local = identity.account_id();
    let local_authority = app.current_manifest_authority(local).map_err(state_error)?;
    let local_endpoint = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    if identity.iroh_endpoint_id() != local_endpoint
        || !local_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.iroh_endpoint_id == local_endpoint)
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    let providers: Vec<_> = if owner == local {
        local_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| entry.iroh_endpoint_id)
            .collect()
    } else {
        require_friend(app, local, owner)?;
        let (snapshot, guard) = app
            .store()
            .peer_governance()
            .snapshot_with_guard(local, owner)
            .map_err(state_error)?;
        if snapshot
            .ok_or(ProfilePhotoError::Unauthorized)?
            .frontier
            .refresh_required
        {
            return Err(ProfilePhotoError::Unauthorized);
        }
        guard
            .current_manifest()
            .ok_or(ProfilePhotoError::Unauthorized)?
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| entry.iroh_endpoint_id)
            .collect()
    };
    if let Some(photo) = read_photo(app, owner, reference)? {
        return Ok(Some(photo));
    }
    let mut request = Vec::with_capacity(REQUEST_BYTES);
    request.extend_from_slice(owner.as_bytes());
    request.extend_from_slice(local.as_bytes());
    request.extend_from_slice(reference.hash.as_bytes());
    request.extend_from_slice(&reference.bytes.to_le_bytes());
    let result = tokio::time::timeout(TRANSFER_TIMEOUT, async {
        for provider in providers
            .into_iter()
            .filter(|provider| *provider != local_endpoint)
        {
            let attempt = tokio::time::timeout(PROVIDER_TIMEOUT, async {
                let address = provider_address(app, local, owner, provider)?;
                let connection = endpoint
                    .connect(address, PROFILE_PHOTO_ALPN)
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
                let (mut send, mut receive) = connection
                    .open_bi()
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
                send.write_all(&request)
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
                send.finish().map_err(|_| ProfilePhotoError::Transport)?;
                let response = receive
                    .read_to_end(PROFILE_SMALL_AVATAR_BYTES + 1)
                    .await
                    .map_err(|_| ProfilePhotoError::Transport)?;
                if response.first() != Some(&1) {
                    return Ok(None);
                }
                let encoded = &response[1..];
                verify(reference, encoded)?;
                let avatar = ProfileSmallAvatar::new(encoded.to_vec())
                    .map_err(|_| ProfilePhotoError::Invalid)?;
                Ok::<_, ProfilePhotoError>(Some(avatar))
            })
            .await;
            if let Ok(Ok(Some(photo))) = attempt {
                return Some((photo, provider));
            }
        }
        None
    })
    .await
    .unwrap_or(None);
    if let Some((photo, provider)) = result {
        // A block or device revocation during the transfer must not install a new copy.
        let current = app.current_manifest_authority(local).map_err(state_error)?;
        let identity = app
            .store()
            .local_identity()
            .map_err(state_error)?
            .ok_or(ProfilePhotoError::Unauthorized)?;
        if identity.account_id() != local
            || identity.iroh_endpoint_id() != local_endpoint
            || !current
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.iroh_endpoint_id == local_endpoint)
        {
            return Err(ProfilePhotoError::Unauthorized);
        }
        if owner == local {
            if !current
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.iroh_endpoint_id == provider)
            {
                return Err(ProfilePhotoError::Unauthorized);
            }
        } else {
            require_friend(app, local, owner)?;
            let (snapshot, guard) = app
                .store()
                .peer_governance()
                .snapshot_with_guard(local, owner)
                .map_err(state_error)?;
            if snapshot
                .ok_or(ProfilePhotoError::Unauthorized)?
                .frontier
                .refresh_required
                || !guard
                    .current_manifest()
                    .ok_or(ProfilePhotoError::Unauthorized)?
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| entry.iroh_endpoint_id == provider)
            {
                return Err(ProfilePhotoError::Unauthorized);
            }
        }
        let newly_available = read_photo(app, owner, reference)?.is_none();
        store_photo(app, owner, &photo)?;
        if newly_available {
            app.notify_profile_photo_ready(owner);
        }
        return Ok(Some(photo));
    }
    Ok(None)
}

/// Optional photo recovery runs once per reconnect, on profile/authority invalidations,
/// and while a referenced photo is still missing. It never changes signed profile state.
pub(crate) struct ProfilePhotoRuntime {
    cancel: tokio_util::sync::CancellationToken,
    join: tokio::task::JoinHandle<()>,
}

impl ProfilePhotoRuntime {
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        account: AccountId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        blobs: Option<hub_net::FilesystemBlobStore>,
    ) -> Self {
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancellation = cancel.clone();
        let join = tokio::spawn(async move {
            let mut invalidations = app.subscribe_state_invalidations();
            let mut retry = tokio::time::interval(Duration::from_secs(30));
            retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let pending = tokio::select! {
                    () = cancellation.cancelled() => return,
                    pending = recover_photos(&app, &endpoint, account, &device, blobs.as_ref()) => pending
                };
                loop {
                    tokio::select! {
                      () = cancellation.cancelled() => return,
                      _ = retry.tick(), if pending => {},
                      received = invalidations.recv() => {
                          if matches!(received, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                              return;
                          }
                          if let Ok(invalidation) = received {
                              if !invalidation.scopes.as_slice().iter().any(|scope| matches!(
                                  scope,
                                  crate::StateInvalidationScope::AccountProjection
                                      | crate::StateInvalidationScope::NetworkRoutes
                              )) {
                                  continue;
                              }
                          }
                      }
                    }
                    break;
                }
            }
        });
        Self { cancel, join }
    }

    pub(crate) async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.join.await
    }
}

async fn recover_photos(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    local: AccountId,
    device: &hub_crypto::DeviceKeyBundle,
    blobs: Option<&hub_net::FilesystemBlobStore>,
) -> bool {
    let identity = match app.store().local_identity() {
        Ok(Some(identity))
            if identity.account_id() == local
                && identity.iroh_endpoint_id().as_bytes() == endpoint.id().as_bytes() =>
        {
            identity
        }
        _ => return false,
    };
    let mut pending = false;
    // Preserve a legacy inline winning photo before any optional network work.
    if let Ok(Some(photo)) = app.profile_avatar(identity.account_id()) {
        if let Err(error) = store_photo(app, local, &photo) {
            tracing::warn!(?error, "profile photo: legacy custody is pending");
            pending = true;
        }
        if let Some(blobs) = blobs {
            if let Err(error) = crate::scoped_room::custody_own_member_photo(app, blobs).await {
                tracing::debug!(
                    ?error,
                    "profile photo: Space member custody remains pending"
                );
                pending = true;
            }
        }
    }
    let Ok(view) = app.current_account_view(local) else {
        return true;
    };
    let mut owners = vec![local];
    owners.extend(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account),
    );
    for owner in owners {
        let reference = match app.profile_avatar_reference(owner) {
            Ok(Some(reference)) => reference,
            _ => continue,
        };
        match read_photo(app, owner, &reference) {
            Ok(Some(_)) => continue,
            Err(error) => {
                // Keep damaged optional files for inspection; never panic or delete signed data.
                tracing::warn!(
                    ?error,
                    "profile photo: stored optional photo is unavailable"
                );
                pending = true;
                continue;
            }
            Ok(None) => {}
        }
        match fetch_profile_photo(app, endpoint, owner, &reference).await {
            Ok(Some(_)) if owner == local => {
                if let Some(blobs) = blobs {
                    if let Err(error) =
                        crate::scoped_room::custody_own_member_photo(app, blobs).await
                    {
                        tracing::debug!(
                            ?error,
                            "profile photo: Space member custody remains pending"
                        );
                        pending = true;
                    }
                }
                app.scoped_rooms().announce_member_profile(device);
            }
            Ok(Some(_)) => {}
            Ok(None) => pending = true,
            Err(error) => {
                tracing::debug!(?error, "profile photo: fetch remains pending");
                pending = true;
            }
        }
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avatar() -> ProfileSmallAvatar {
        let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8; 4], bytes: &[u8]| {
            encoded.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            encoded.extend_from_slice(kind);
            encoded.extend_from_slice(bytes);
            encoded.extend_from_slice(&[0; 4]);
        };
        let mut header = 1_u32.to_be_bytes().to_vec();
        header.extend_from_slice(&1_u32.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"IDAT", &[0x78; 8]);
        chunk(b"IEND", &[]);
        ProfileSmallAvatar::new(encoded).unwrap()
    }

    #[test]
    fn verified_photo_survives_reopen_and_is_scoped_to_its_owner() {
        let directory = tempfile::tempdir().unwrap();
        let owner = AccountId::from_bytes([11; 32]);
        let other = AccountId::from_bytes([12; 32]);
        let photo = avatar();
        let reference;
        {
            let app = HubApp::open(Some(directory.path())).unwrap();
            reference = store_photo(&app, owner, &photo).unwrap();
            assert_eq!(store_photo(&app, owner, &photo).unwrap(), reference);
            assert!(read_photo(&app, other, &reference).unwrap().is_none());
        }
        let reopened = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(
            read_photo(&reopened, owner, &reference).unwrap(),
            Some(photo)
        );
    }

    #[test]
    fn corrupt_hash_wrong_size_and_invalid_image_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let owner = AccountId::from_bytes([13; 32]);
        let photo = avatar();
        let reference = store_photo(&app, owner, &photo).unwrap();
        let mut wrong_size = reference;
        wrong_size.bytes += 1;
        assert!(matches!(
            read_photo(&app, owner, &wrong_size),
            Err(ProfilePhotoError::Invalid)
        ));
        let mut corrupt = photo.as_slice().to_vec();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 1;
        std::fs::write(photo_path(&app, owner, &reference), &corrupt).unwrap();
        assert!(matches!(
            read_photo(&app, owner, &reference),
            Err(ProfilePhotoError::Invalid)
        ));
        let invalid = ProfileSmallAvatar::new(vec![1; 20]).unwrap();
        assert!(matches!(
            store_photo(&app, owner, &invalid),
            Err(ProfilePhotoError::Invalid)
        ));
    }

    #[test]
    fn concurrent_same_hash_custody_never_exposes_partial_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let owner = AccountId::from_bytes([14; 32]);
        let photo = avatar();
        let reference = ProfileAvatarBlobRef::of(photo.as_slice()).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let app = Arc::clone(&app);
                let photo = photo.clone();
                scope.spawn(move || {
                    assert_eq!(store_photo(&app, owner, &photo).unwrap(), reference);
                    assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
                });
            }
        });
        assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
    }

    #[test]
    fn custody_failure_does_not_publish_a_reference_or_modify_an_existing_photo() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let owner = AccountId::from_bytes([15; 32]);
        let other = AccountId::from_bytes([16; 32]);
        let photo = avatar();
        let reference = store_photo(&app, owner, &photo).unwrap();
        std::fs::write(
            app.data_dir()
                .join("profile-photos")
                .join(hex(other.as_bytes())),
            b"blocked",
        )
        .unwrap();
        assert!(store_photo(&app, other, &photo).is_err());
        assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
    }

    #[test]
    fn current_account_endpoint_is_authorized_without_a_space_and_unknown_peers_are_denied() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("profile-photo-authorization");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let owner = identity.account_id();
        let endpoint = identity.iroh_endpoint_id();
        assert!(authorize(&app, owner, endpoint, owner, endpoint).is_ok());
        assert!(matches!(
            authorize(
                &app,
                owner,
                endpoint,
                owner,
                IrohEndpointId::from_bytes([91; 32])
            ),
            Err(ProfilePhotoError::Unauthorized)
        ));
        assert!(matches!(
            authorize(
                &app,
                owner,
                endpoint,
                AccountId::from_bytes([92; 32]),
                endpoint
            ),
            Err(ProfilePhotoError::Unauthorized)
        ));
        assert!(matches!(
            authorize(
                &app,
                AccountId::from_bytes([93; 32]),
                endpoint,
                owner,
                endpoint
            ),
            Err(ProfilePhotoError::Unauthorized)
        ));
    }

    #[cfg(windows)]
    struct NetworkAccount {
        app: Arc<HubApp>,
        _directory: tempfile::TempDir,
    }

    #[cfg(windows)]
    impl NetworkAccount {
        fn new(initialized: bool) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
            if initialized {
                app.create_account(crate::InitialVaultProtector::WindowsUser)
                    .unwrap();
            }
            Self {
                app,
                _directory: directory,
            }
        }
    }

    #[cfg(windows)]
    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            .try_into()
            .unwrap()
    }

    #[cfg(windows)]
    async fn bounded<F: std::future::Future>(future: F) -> F::Output {
        tokio::time::timeout(Duration::from_secs(30), future)
            .await
            .expect("photo fixture deadline")
    }

    #[cfg(windows)]
    async fn mailbox(marker: u8) -> (IrohEndpoint, crate::DefaultMailboxRoute) {
        let endpoint = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[marker; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let route = crate::DefaultMailboxRoute::from_endpoint_addr(endpoint.addr()).unwrap();
        (endpoint, route)
    }

    #[cfg(windows)]
    async fn request_raw(
        endpoint: &IrohEndpoint,
        provider: &crate::AccountProtocolServer,
        requester: AccountId,
        reference: &ProfileAvatarBlobRef,
    ) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
        let connection = endpoint
            .connect(provider.endpoint_addr(), PROFILE_PHOTO_ALPN)
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        let (mut send, mut receive) = connection
            .open_bi()
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        let mut request = Vec::new();
        request.extend_from_slice(provider.identity().account_id().as_bytes());
        request.extend_from_slice(requester.as_bytes());
        request.extend_from_slice(reference.hash.as_bytes());
        request.extend_from_slice(&reference.bytes.to_le_bytes());
        send.write_all(&request)
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        send.finish().map_err(|_| ProfilePhotoError::Transport)?;
        let response = receive
            .read_to_end(PROFILE_SMALL_AVATAR_BYTES + 1)
            .await
            .map_err(|_| ProfilePhotoError::Transport)?;
        if response.first() != Some(&1) {
            return Ok(None);
        }
        verify(reference, &response[1..])?;
        Ok(Some(
            ProfileSmallAvatar::new(response[1..].to_vec())
                .map_err(|_| ProfilePhotoError::Invalid)?,
        ))
    }

    #[cfg(windows)]
    fn revoke_sibling(app: &HubApp, device: hub_core::ids::DeviceId, generation: u32) {
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        let proof = app.current_manifest_proof(owner).unwrap();
        let proof: hub_core::manifest::ManifestGovernanceProof =
            hub_core::codec::decode_canonical_body(proof.as_slice()).unwrap();
        let height = proof
            .governance_operations
            .as_slice()
            .iter()
            .map(|operation| operation.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        let root = app.unlock_local_root_windows().unwrap();
        let operation = root
            .root()
            .revoke_device(
                device,
                generation,
                0,
                None,
                proof.manifest.id_body.governance_heads.clone(),
                height,
            )
            .unwrap();
        let mut operations = proof.governance_operations.as_slice().to_vec();
        operations.push(operation.clone());
        let advanced = hub_viewbase::validate_complete_governance(owner, &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&advanced, &operations).unwrap();
        app.store()
            .append_governance_with_manifest(
                &operation,
                proof.manifest.id_body.governance_heads.as_slice(),
                &catalog.validated_manifest(advanced.manifest_id).unwrap(),
            )
            .unwrap();
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sibling_without_a_space_fetches_after_sync_and_revocation_before_send_denies_it() {
        let owner = NetworkAccount::new(true);
        let sibling = NetworkAccount::new(false);
        let pending = bounded(crate::PendingDevicePairing::start(
            Arc::clone(&sibling.app),
            hub_net::EndpointMode::LocalOnly,
        ))
        .await
        .unwrap();
        let qr = hub_core::pairing_code::decode_pairing_qr(pending.pairing_code()).unwrap();
        let joining = tokio::spawn(pending.complete());
        let approver = bounded(crate::PairingApproverServer::approve(
            Arc::clone(&owner.app),
            &qr,
            hub_net::EndpointMode::LocalOnly,
        ))
        .await
        .unwrap();
        bounded(joining).await.unwrap().unwrap();
        bounded(approver.shutdown()).await.unwrap();
        let (mailbox_endpoint, route) = mailbox(0x9a).await;
        let server = bounded(crate::AccountProtocolServer::start_with_mailbox_route(
            Arc::clone(&owner.app),
            hub_net::EndpointMode::LocalOnly,
            &route,
        ))
        .await
        .unwrap();
        let node = bounded(
            sibling
                .app
                .unlock_local_device_windows()
                .unwrap()
                .bind(hub_net::EndpointMode::LocalOnly),
        )
        .await
        .unwrap();
        let photo = avatar();
        let reference = store_photo(&owner.app, server.identity().account_id(), &photo).unwrap();
        assert_eq!(
            bounded(request_raw(
                node.endpoint(),
                &server,
                node.identity().account_id(),
                &reference
            ))
            .await
            .unwrap(),
            Some(photo.clone())
        );
        assert_eq!(
            bounded(fetch_profile_photo(
                &sibling.app,
                node.endpoint(),
                node.identity().account_id(),
                &reference
            ))
            .await
            .unwrap(),
            Some(photo.clone())
        );

        let mut changed = photo.as_slice().to_vec();
        changed[41] ^= 1;
        let changed = ProfileSmallAvatar::new(changed).unwrap();
        owner
            .app
            .profile_authoring()
            .set(
                &server.signing_device(),
                crate::ProfileUpdate {
                    display_name: hub_core::domain::ProfileDisplayName::new(
                        "Photo owner".to_owned(),
                    )
                    .unwrap(),
                    about: None,
                    status: None,
                    avatar: crate::ProfileAvatarUpdate::Set(changed.clone()),
                    banner: crate::ProfileBannerUpdate::Keep,
                },
                now_ms(),
            )
            .unwrap();
        let reference = owner
            .app
            .profile_avatar_reference(server.identity().account_id())
            .unwrap()
            .unwrap();
        assert!(
            read_photo(&sibling.app, node.identity().account_id(), &reference)
                .unwrap()
                .is_none()
        );
        let worker = ProfilePhotoRuntime::spawn(
            Arc::clone(&sibling.app),
            node.endpoint().clone(),
            node.identity().account_id(),
            node.shared_signing_device(),
            None,
        );
        bounded(sibling.app.account_sync().sync_peer(
            &node,
            server.endpoint_addr(),
            server.identity().device_id(),
            server.identity().device_generation(),
            &mut OsEntropy,
        ))
        .await
        .unwrap();
        bounded(async {
            loop {
                if sibling
                    .app
                    .profile_avatar(node.identity().account_id())
                    .ok()
                    .flatten()
                    == Some(changed.clone())
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        bounded(worker.shutdown()).await.unwrap();
        let app = Arc::clone(&owner.app);
        let identity = node.identity();
        before_send_hooks().lock().unwrap().insert(
            server.identity().account_id(),
            Box::new(move || {
                revoke_sibling(&app, identity.device_id(), identity.device_generation());
            }),
        );
        assert!(
            bounded(request_raw(
                node.endpoint(),
                &server,
                node.identity().account_id(),
                &reference
            ))
            .await
            .is_err()
        );
        assert!(
            bounded(request_raw(
                node.endpoint(),
                &server,
                node.identity().account_id(),
                &reference
            ))
            .await
            .is_err()
        );
        bounded(node.shutdown()).await;
        bounded(server.shutdown()).await.unwrap();
        bounded(mailbox_endpoint.close()).await;
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn friends_fetch_without_a_space_but_unaccepted_and_blocked_peers_are_denied() {
        let owner = NetworkAccount::new(true);
        let friend = NetworkAccount::new(true);
        let (mailbox_endpoint, route) = mailbox(0x9b).await;
        let owner_server = bounded(crate::AccountProtocolServer::start_with_mailbox_route(
            Arc::clone(&owner.app),
            hub_net::EndpointMode::LocalOnly,
            &route,
        ))
        .await
        .unwrap();
        let friend_server = bounded(crate::AccountProtocolServer::start_with_mailbox_route(
            Arc::clone(&friend.app),
            hub_net::EndpointMode::LocalOnly,
            &route,
        ))
        .await
        .unwrap();
        let photo = avatar();
        let reference =
            store_photo(&owner.app, owner_server.identity().account_id(), &photo).unwrap();
        assert!(
            bounded(request_raw(
                friend_server.endpoint(),
                &owner_server,
                friend_server.identity().account_id(),
                &reference
            ))
            .await
            .is_err()
        );
        let card = friend
            .app
            .prepared_local_hub_card(now_ms())
            .unwrap()
            .unwrap()
            .card()
            .clone();
        let request = bounded(
            crate::friend_request_outbound::send_friend_request_on_endpoint(
                &owner.app,
                owner_server.endpoint(),
                &owner_server.signing_device(),
                &card,
                hub_core::friend::FriendDisplayName::new("Photo owner".to_owned()).unwrap(),
                now_ms(),
            ),
        )
        .await
        .unwrap();
        bounded(
            crate::friend_request_outbound::send_friend_accept_on_endpoint(
                &friend.app,
                friend_server.identity(),
                friend_server.endpoint(),
                &friend_server.signing_device(),
                request.request_id,
                now_ms(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(request_raw(
                friend_server.endpoint(),
                &owner_server,
                friend_server.identity().account_id(),
                &reference
            ))
            .await
            .unwrap(),
            Some(photo.clone())
        );
        assert_eq!(
            bounded(fetch_profile_photo(
                &friend.app,
                friend_server.endpoint(),
                owner_server.identity().account_id(),
                &reference
            ))
            .await
            .unwrap(),
            Some(photo)
        );
        let app = Arc::clone(&owner.app);
        let device = owner_server.signing_device();
        let peer = friend_server.identity().account_id();
        before_send_hooks().lock().unwrap().insert(
            owner_server.identity().account_id(),
            Box::new(move || {
                app.friend_private_decisions()
                    .block(&device, peer, now_ms())
                    .unwrap();
            }),
        );
        assert!(
            bounded(request_raw(
                friend_server.endpoint(),
                &owner_server,
                peer,
                &reference
            ))
            .await
            .is_err()
        );
        assert!(
            bounded(request_raw(
                friend_server.endpoint(),
                &owner_server,
                peer,
                &reference
            ))
            .await
            .is_err()
        );
        bounded(friend_server.shutdown()).await.unwrap();
        bounded(owner_server.shutdown()).await.unwrap();
        bounded(mailbox_endpoint.close()).await;
    }
}
