use super::*;
use hub_core::{
    profile_photo::{ProfilePhotoRequest, ProfilePhotoResponse},
    wire::WireVersion,
};
use hub_net::{
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, ProtocolAcceptError, read_wire_body,
    write_wire_body,
};

fn state_error(error: impl std::error::Error + Send + Sync + 'static) -> ProfilePhotoError {
    ProfilePhotoError::Authority(Box::new(error))
}

/// The one current-participant gate for serving, initial fetch, and post-transfer keep.
pub(crate) fn participants(
    app: &HubApp,
    local: AccountId,
    local_endpoint: IrohEndpointId,
    other: AccountId,
    remote: Option<IrohEndpointId>,
) -> Result<Vec<IrohEndpointId>, ProfilePhotoError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(state_error)?
        .ok_or(ProfilePhotoError::Unauthorized)?;
    if identity.account_id() != local || identity.iroh_endpoint_id() != local_endpoint {
        return Err(ProfilePhotoError::Unauthorized);
    }
    let authority = app.current_manifest_authority(local).map_err(state_error)?;
    let manifest = authority.manifest();
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
                && entry.iroh_endpoint_id == local_endpoint
        })
    {
        return Err(ProfilePhotoError::Unauthorized);
    }
    let endpoints = if other == local {
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| entry.iroh_endpoint_id)
            .collect::<Vec<_>>()
    } else {
        if app
            .account_block(local, other)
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
            .any(|contact| contact.peer_account == other && contact.state == ContactState::ACCEPTED)
        {
            return Err(ProfilePhotoError::Unauthorized);
        }
        let (snapshot, guard) = app
            .store()
            .peer_governance()
            .snapshot_with_guard(local, other)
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
        if manifest.id_body.account_id != other {
            return Err(ProfilePhotoError::Unauthorized);
        }
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| entry.iroh_endpoint_id)
            .collect::<Vec<_>>()
    };
    if remote.is_some_and(|remote| !endpoints.contains(&remote)) {
        return Err(ProfilePhotoError::Unauthorized);
    }
    Ok(endpoints)
}

pub(crate) fn authorize(
    app: &HubApp,
    owner: AccountId,
    provider: IrohEndpointId,
    requester: AccountId,
    remote: IrohEndpointId,
) -> Result<(), ProfilePhotoError> {
    participants(app, owner, provider, requester, Some(remote)).map(|_| ())
}

include!("protocol_provider.rs");

pub(super) fn route_fingerprint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    owner: AccountId,
) -> Result<[u8; 32], ProfilePhotoError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(state_error)?
        .ok_or(ProfilePhotoError::Unauthorized)?;
    let local = identity.account_id();
    let local_endpoint = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let endpoints = participants(app, local, local_endpoint, owner, None)?;
    let mut hasher = blake3::Hasher::new();
    if owner == local {
        hasher.update(
            app.current_manifest_authority(local)
                .map_err(state_error)?
                .manifest()
                .manifest_id
                .as_bytes(),
        );
    } else {
        let (_, guard) = app
            .store()
            .peer_governance()
            .snapshot_with_guard(local, owner)
            .map_err(state_error)?;
        hasher.update(
            guard
                .current_manifest()
                .ok_or(ProfilePhotoError::Unauthorized)?
                .manifest_id
                .as_bytes(),
        );
    }
    for provider in endpoints {
        hasher.update(provider.as_bytes());
        if let Ok(address) = provider_address(app, local, owner, provider) {
            hasher.update(format!("{address:?}").as_bytes());
        }
    }
    Ok(*hasher.finalize().as_bytes())
}

pub(crate) struct ProfilePhotoHandler {
    app: Arc<HubApp>,
    owner: AccountId,
    provider: IrohEndpointId,
}
impl fmt::Debug for ProfilePhotoHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfilePhotoHandler")
            .field("alpn", &PROFILE_PHOTO_ALPN)
            .finish_non_exhaustive()
    }
}
impl ProfilePhotoHandler {
    pub(crate) fn new(app: Arc<HubApp>, owner: AccountId, provider: IrohEndpointId) -> Self {
        Self {
            app,
            owner,
            provider,
        }
    }
    async fn serve(&self, connection: HubConnection) -> Result<(), ProfilePhotoError> {
        let mut stream = connection.accept_bi().await?;
        let request: ProfilePhotoRequest =
            read_wire_body(stream.recv_mut(), PROVIDER_TIMEOUT).await?;
        if request.owner_account != self.owner {
            return Err(ProfilePhotoError::Unauthorized);
        }
        let remote = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        // LOW-5 (TH-32): the requester's standing is judged, and the photo read, within the
        // protocol's work permits, none held while the requester's bytes are awaited.
        let work = self.admit_work().await?;
        authorize(
            &self.app,
            self.owner,
            self.provider,
            request.requester_account,
            remote,
        )?;
        drop(work);
        stream.require_request_end(PROVIDER_TIMEOUT).await?;
        let work = self.admit_work().await?;
        let photo = read_photo(&self.app, self.owner, &request.photo)?;
        #[cfg(test)]
        {
            let hook = before_send_hooks()
                .lock()
                .unwrap()
                .remove(&(Arc::as_ptr(&self.app) as usize));
            if let Some(hook) = hook {
                hook();
            }
        }
        authorize(
            &self.app,
            self.owner,
            self.provider,
            request.requester_account,
            remote,
        )?;
        drop(work);
        let response = ProfilePhotoResponse {
            version: WireVersion::new(),
            photo,
            ext: Default::default(),
        };
        write_wire_body(stream.send_mut(), &response, PROVIDER_TIMEOUT).await?;
        stream.finish_response(PROVIDER_TIMEOUT).await?;
        Ok(())
    }

    /// One of the protocol's work permits (`crate::responder_work`).
    async fn admit_work(&self) -> Result<tokio::sync::OwnedSemaphorePermit, ProfilePhotoError> {
        self.app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::ProfilePhoto)
            .await
            .ok_or(ProfilePhotoError::Transport)
    }
}
impl HubProtocolHandler for ProfilePhotoHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        self.serve(connection)
            .await
            .map_err(ProtocolAcceptError::from_err)
    }
}

pub async fn fetch_profile_photo(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    owner: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
    reference
        .validate_shape()
        .map_err(|_| ProfilePhotoError::Invalid)?;
    let identity = app
        .store()
        .local_identity()
        .map_err(state_error)?
        .ok_or(ProfilePhotoError::Unauthorized)?;
    let local = identity.account_id();
    let local_endpoint = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let providers = participants(app, local, local_endpoint, owner, None)?;
    match read_photo(app, owner, reference) {
        Ok(Some(photo)) => return Ok(Some(photo)),
        Ok(None) => {}
        Err(ProfilePhotoError::Invalid) => {
            custody::discard_damaged_friend_photo(app, local, owner, reference);
        }
        Err(error) => return Err(error),
    }
    let result = tokio::time::timeout(TRANSFER_TIMEOUT, async {
        for provider in providers
            .into_iter()
            .filter(|provider| *provider != local_endpoint)
        {
            let attempt = tokio::time::timeout(PROVIDER_TIMEOUT, async {
                let address = provider_address(app, local, owner, provider)?;
                #[cfg(test)]
                note_photo_dial(app);
                let connection = HubDialer::new(HubProtocol::ProfilePhoto)
                    .connect(endpoint, address)
                    .await?;
                let mut stream = connection.open_bi().await?;
                let request = ProfilePhotoRequest {
                    version: WireVersion::new(),
                    owner_account: owner,
                    requester_account: local,
                    photo: *reference,
                    ext: Default::default(),
                };
                write_wire_body(stream.send_mut(), &request, PROVIDER_TIMEOUT).await?;
                stream.finish_request()?;
                let response: ProfilePhotoResponse =
                    read_wire_body(stream.recv_mut(), PROVIDER_TIMEOUT).await?;
                stream.require_response_end(PROVIDER_TIMEOUT).await?;
                if let Some(photo) = response.photo {
                    verify(reference, photo.as_slice())?;
                    return Ok::<_, ProfilePhotoError>(Some(photo));
                }
                Ok(None)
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
    let Some((photo, provider)) = result else {
        return Ok(None);
    };
    participants(app, local, local_endpoint, owner, Some(provider))?;
    // Historical own hashes remain user content. Friends retain only their advertised current
    // reference; an in-flight older request may return bytes but never recreate a stale cache.
    let retain = owner == local
        || app.profile_avatar_reference(owner).map_err(state_error)? == Some(*reference);
    if retain {
        let newly_available = !matches!(read_photo(app, owner, reference), Ok(Some(_)));
        store_photo(app, owner, &photo)?;
        // A newly accepted friend's request preview stood in for this photo until now.
        app.prune_request_previews(local);
        if newly_available {
            app.notify_profile_photo_ready(owner);
        }
    }
    Ok(Some(photo))
}
