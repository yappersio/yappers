pub(crate) fn provider_address(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    provider: IrohEndpointId,
) -> Result<hub_net::IrohEndpointAddr, ProfilePhotoError> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ProfilePhotoError::Clock)?
        .as_millis();
    let now_ms = u64::try_from(now_ms).map_err(|_| ProfilePhotoError::Clock)?;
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
