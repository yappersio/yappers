use super::*;

pub(super) struct AccountNetworkRoutes {
    pub(super) authority_manifest_id: ManifestId,
    pub(super) delivery_peers: BTreeSet<AccountId>,
    pub(super) report: AccountNetworkRouteReport,
    pub(super) delivery: Vec<DeliveryRetryRoute>,
    /// One route per other active device of the account, by the device.
    pub(super) manifest_refresh: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    pub(super) account_sync: Vec<AccountSyncRoute>,
    /// R-NET-1: the endpoints of the account's other active devices and of
    /// its accepted contacts' active devices.
    pub(super) known_endpoints: BTreeSet<IrohEndpointId>,
    pub(super) peer_endpoints: BTreeMap<AccountId, BTreeSet<IrohEndpointId>>,
    pub(super) peer_reports: BTreeMap<AccountId, AccountNetworkRouteReport>,
    pub(super) sibling_endpoints: BTreeSet<IrohEndpointId>,
}

/// Test round 1, T1: the manifest refresh routes a reconcile arms of
/// `current`, the account's other active devices' routes as just built:
/// only one for a device `armed` holds no route of, or another one -- a
/// device new to this runtime, or one whose destination moved. Every
/// same-account refresh adopts the sibling's HubCard as the account's card
/// here, which this device's route publication then replaces with its own
/// card at once, and a refresh that changed anything asks for a reconcile.
/// Arming every route on every reconcile therefore had each device of a
/// paired account refresh from the other on every refresh interval, without
/// end, each refresh telling the network its routes changed.
/// Unresolved contacts are re-armed so a completed in-flight refresh cannot
/// hide a newer refresh requirement with the same signer and destination.
pub(super) fn manifest_refresh_routes_to_arm(
    armed: &BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    current: &BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
) -> Vec<ManifestRefreshRetryRoute> {
    current
        .iter()
        .filter(|(device, route)| route.is_contact() || armed.get(*device) != Some(*route))
        .map(|(_, route)| route.clone())
        .collect()
}

pub(super) fn build_routes(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    authority: &crate::CurrentManifestAuthority,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    // T8: a relationship publication left for the network holds its gate, which refuses an
    // ordinary view rebuild (SW-23). Routes are read-only, so they read the published rows with
    // the moved peers reduced again, as the account projection does, and the network starts to
    // complete it.
    let checkpoint = match app.rebuild_account_view(identity.account_id()) {
        Ok(checkpoint) => checkpoint,
        Err(error) if error.publication_in_flight() => {
            crate::account_view_publication::read_account_view_unpublished(
                app,
                identity.account_id(),
            )?
            .materialize_checkpoint()
            .map_err(|error| {
                crate::RebuildAccountViewError::Store(
                    hub_store::AccountViewCheckpointStoreError::Store(error),
                )
            })?
        }
        Err(error) => return Err(error.into()),
    };
    let removal_peers = crate::queued_friend_control::owned_removals_for_view(
        app,
        &device,
        identity.account_id(),
        &checkpoint,
    )
    .map_err(|error| {
        DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::OwnedControlSource(
            Box::new(error),
        ))
    })?;
    build_routes_selected(
        app,
        identity,
        device,
        authority,
        &checkpoint,
        None,
        &removal_peers,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_routes_selected(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    authority: &crate::CurrentManifestAuthority,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    selected: Option<&BTreeSet<AccountId>>,
    removal_peers: &BTreeMap<AccountId, hub_core::ids::DeliveryId>,
    include_siblings: bool,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    let manifest = authority.manifest();
    if checkpoint.snapshot.id_body.manifest.manifest_id != manifest.manifest_id {
        return Err(AccountNetworkRuntimeError::AuthorityChanged {
            started_manifest_id: manifest.manifest_id,
            current_manifest_id: checkpoint.snapshot.id_body.manifest.manifest_id,
        });
    }
    let mut delivery = Vec::new();
    let mut delivery_peers = BTreeSet::new();
    let mut known_endpoints = BTreeSet::new();
    let mut direct_only_peers = 0_u16;
    let mut unresolved_delivery_peers = 0_u16;
    let mut contact_refresh = Vec::new();
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    let selected_contact = |peer: &AccountId| {
        contacts
            .binary_search_by_key(peer, |contact| contact.peer_account)
            .ok()
            .map(|index| &contacts[index])
    };
    let ordinary_peers = match selected {
        Some(peers) => peers
            .iter()
            .filter(|peer| {
                selected_contact(peer).is_some_and(|contact| {
                    contact.state == ContactState::PENDING
                        || contact.state == ContactState::ACCEPTED
                })
            })
            .copied()
            .collect::<BTreeSet<_>>(),
        None => contacts
            .iter()
            .filter(|contact| {
                contact.state == ContactState::PENDING || contact.state == ContactState::ACCEPTED
            })
            .map(|contact| contact.peer_account)
            .collect(),
    };
    let accepted_peers = ordinary_peers
        .iter()
        .filter(|peer| {
            selected_contact(peer).is_some_and(|contact| contact.state == ContactState::ACCEPTED)
        })
        .copied()
        .collect::<BTreeSet<_>>();
    let mut peer_endpoints = BTreeMap::new();
    let mut peer_reports = BTreeMap::new();
    let mut sibling_endpoints = BTreeSet::new();
    // Ordinary peers come first: they never exceed the route caps, and removal-only peers past
    // them are left out (logged) rather than failing the start.
    let mut skipped_removal_peers = 0_usize;
    for peer_account in ordinary_peers
        .iter()
        .chain(
            removal_peers
                .keys()
                .filter(|peer| !ordinary_peers.contains(peer)),
        )
        .copied()
    {
        if !ordinary_peers.contains(&peer_account)
            && (delivery.len() >= crate::delivery_retry_runtime::MAX_DELIVERY_RETRY_ROUTES
                || contact_refresh.len() >= hub_core::limits::MAX_RELATIONSHIP_PEERS)
        {
            skipped_removal_peers += 1;
            continue;
        }
        let before = (
            delivery.len(),
            direct_only_peers,
            unresolved_delivery_peers,
            contact_refresh.len(),
        );
        let peer_result = (|| -> Result<(), AccountNetworkRuntimeError> {
            let removal_only = !ordinary_peers.contains(&peer_account);
            let snapshot = match app.store().hub_cards().current(peer_account) {
                Ok(snapshot) => snapshot,
                Err(error) if is_peer_card_authority_conflict(&error) => {
                    tracing::warn!(peer = ?peer_account, ?error, "account network: contact card authority conflicts");
                    None
                }
                Err(error) => return Err(error.into()),
            };
            let Some(snapshot) = snapshot else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                if accepted_peers.contains(&peer_account) {
                    // Current peer-root evidence independently authorizes mailbox encryption
                    // and known-contact admission while live-card synchronization is pending.
                    if let Ok(manifest) = crate::delivery_retry::recipient_devices::current_manifest(
                        app,
                        identity.account_id(),
                        peer_account,
                    ) {
                        let endpoints = manifest
                            .id_body
                            .active_devices
                            .as_slice()
                            .iter()
                            .map(|entry| entry.iroh_endpoint_id)
                            .collect::<BTreeSet<_>>();
                        known_endpoints.extend(endpoints.iter().copied());
                        peer_endpoints.insert(peer_account, endpoints);
                        match DeliveryRetryRoute::new_mailbox_fallback(
                            app,
                            Arc::clone(&device),
                            identity.account_id(),
                            peer_account,
                        ) {
                            Ok(route) => {
                                delivery.push(route);
                                delivery_peers.insert(peer_account);
                            }
                            Err(error) => tracing::debug!(
                                ?peer_account,
                                ?error,
                                "account network: cardless mailbox placement remains pending"
                            ),
                        }
                        if let Ok(candidates) =
                            crate::delivery_retry::recipient_devices::refresh_candidates(
                                app,
                                identity.account_id(),
                                peer_account,
                                now_ms()?,
                            )
                            && let Some(candidate) = candidates.first()
                        {
                            contact_refresh.push((
                                (peer_account, candidate.device_id, candidate.generation),
                                ManifestRefreshRetryRoute::new_for_contact(
                                    identity.account_id(),
                                    peer_account,
                                    candidate.device_id,
                                    candidate.generation,
                                    candidate.destination.clone(),
                                ),
                            ));
                        }
                    }
                }
                return Ok(());
            };
            if accepted_peers.contains(&peer_account) {
                peer_endpoints.insert(
                    peer_account,
                    snapshot
                        .manifest()
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .map(|entry| entry.iroh_endpoint_id)
                        .collect::<BTreeSet<_>>(),
                );
                known_endpoints.extend(
                    snapshot
                        .manifest()
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .map(|entry| entry.iroh_endpoint_id),
                );
            }
            let Some(card) = snapshot.cards().first() else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                return Ok(());
            };
            let Some(entry) = card_signer_entry(
                snapshot.manifest().id_body.active_devices.as_slice(),
                card.unsigned.signer_device_id,
                card.unsigned.signer_device_generation,
            ) else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                return Ok(());
            };
            let observed_now_ms = now_ms()?;
            let prepared_route = (|| {
                let route = DeliveryRetryRoute::new_for_peer_card(
                    app,
                    Arc::clone(&device),
                    identity.account_id(),
                    peer_account,
                    observed_now_ms,
                    card,
                )?
                .with_manifest_refresh(
                    Arc::clone(app),
                    Arc::clone(&device),
                    entry.device_id,
                    entry.device_generation,
                )?;
                route.with_mailbox(app, Arc::clone(&device))
            })();
            let route = match prepared_route {
                Ok(route) => route,
                Err(error) if is_unresolved_contact_route(&error) => {
                    tracing::warn!(peer = ?peer_account, ?error, "account network: a contact has no delivery route");
                    unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                    if accepted_peers.contains(&peer_account) {
                        let candidates =
                            match crate::delivery_retry::recipient_devices::refresh_candidates(
                                app,
                                identity.account_id(),
                                peer_account,
                                observed_now_ms,
                            ) {
                                Ok(candidates) => candidates,
                                Err(error) => {
                                    tracing::warn!(
                                        ?peer_account,
                                        ?error,
                                        "account network: current contact refresh candidates are unavailable; retaining the verified historical signer route"
                                    );
                                    Vec::new()
                                }
                            };
                        // 0.0.1 test #66: the card's signer may be the very device the
                        // contact replaced -- wiped, restored on a new device -- so every current
                        // device is asked, and whichever answers brings the new card.
                        if candidates.is_empty() {
                            match device_destination(
                                entry.iroh_endpoint_id,
                                card.unsigned.route.as_ref(),
                            ) {
                                Ok(destination) => contact_refresh.push((
                                    (peer_account, entry.device_id, entry.device_generation),
                                    ManifestRefreshRetryRoute::new_for_contact(
                                        identity.account_id(),
                                        peer_account,
                                        entry.device_id,
                                        entry.device_generation,
                                        destination,
                                    ),
                                )),
                                Err(error) => tracing::warn!(
                                    ?peer_account,
                                    ?error,
                                    "account network: historical contact refresh hints are invalid"
                                ),
                            }
                        } else {
                            tracing::info!(
                                peer = ?peer_account,
                                devices = candidates.len(),
                                "account network: refreshing a contact's authority from its current devices"
                            );
                        }
                        for candidate in candidates {
                            contact_refresh.push((
                                (peer_account, candidate.device_id, candidate.generation),
                                ManifestRefreshRetryRoute::new_for_contact(
                                    identity.account_id(),
                                    peer_account,
                                    candidate.device_id,
                                    candidate.generation,
                                    candidate.destination,
                                ),
                            ));
                        }
                        // The independent current ticket repository supplies placement;
                        // the current root endpoint is only a refresh seed, never a data dial.
                        match DeliveryRetryRoute::new_mailbox_fallback(
                            app,
                            Arc::clone(&device),
                            identity.account_id(),
                            peer_account,
                        ) {
                            Ok(route) => {
                                delivery.push(route);
                                delivery_peers.insert(peer_account);
                            }
                            Err(error) => tracing::warn!(
                                ?peer_account,
                                ?error,
                                "account network: current contact placement is unavailable"
                            ),
                        }
                        return Ok(());
                    }
                    match device_destination(entry.iroh_endpoint_id, card.unsigned.route.as_ref()) {
                        Ok(destination) => contact_refresh.push((
                            (peer_account, entry.device_id, entry.device_generation),
                            ManifestRefreshRetryRoute::new_for_contact(
                                identity.account_id(),
                                peer_account,
                                entry.device_id,
                                entry.device_generation,
                                destination,
                            ),
                        )),
                        Err(error) => {
                            tracing::warn!(
                                ?error,
                                "account network: contact refresh hints are invalid"
                            )
                        }
                    }
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            };
            let route = if removal_only {
                route.for_owned_removal(removal_peers[&peer_account])
            } else {
                route
            };
            let repo = app.store().mailbox();
            if accepted_peers.contains(&peer_account)
                && repo
                    .needs_ticket_refresh(identity.account_id(), peer_account)
                    .unwrap_or(false)
            {
                contact_refresh.push((
                    (peer_account, entry.device_id, entry.device_generation),
                    ManifestRefreshRetryRoute::new_for_contact(
                        identity.account_id(),
                        peer_account,
                        entry.device_id,
                        entry.device_generation,
                        device_destination(entry.iroh_endpoint_id, card.unsigned.route.as_ref())?,
                    )
                    .requiring_ticket(),
                ));
            }
            delivery.push(route);
            delivery_peers.insert(peer_account);
            Ok(())
        })();
        if let Err(error) = peer_result {
            // One bad contact or card row never fails the build: the peer stays unresolved
            // until its next change or reconcile.
            tracing::warn!(peer = ?peer_account, ?error, "account network: a contact route could not be built");
            if delivery.len() > before.0 {
                delivery_peers.remove(&peer_account);
            }
            delivery.truncate(before.0);
            contact_refresh.truncate(before.3);
            peer_endpoints.remove(&peer_account);
            direct_only_peers = before.1;
            unresolved_delivery_peers = before.2.saturating_add(1);
        }
        peer_reports.insert(
            peer_account,
            AccountNetworkRouteReport {
                delivery_routes: (delivery.len() - before.0) as u16,
                direct_only_peers: direct_only_peers.saturating_sub(before.1),
                unresolved_delivery_peers: unresolved_delivery_peers.saturating_sub(before.2),
                manifest_refresh_routes: (contact_refresh.len() - before.3) as u16,
                ..AccountNetworkRouteReport::default()
            },
        );
    }

    if skipped_removal_peers > 0 {
        tracing::warn!(
            skipped = skipped_removal_peers,
            "account network: more peers than routes; removal-only peers past the cap wait"
        );
    }
    let mut manifest_refresh = BTreeMap::new();
    let mut account_sync = Vec::new();
    let unresolved_manifest_devices = 0_u16;
    let route_authority = authority
        .governance()
        .authority_snapshot()
        .map_err(crate::ManifestAuthorityError::from)?;
    let observed_now_ms = now_ms()?;
    if include_siblings {
        for entry in manifest.id_body.active_devices.as_slice() {
            if entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
            {
                continue;
            }
            known_endpoints.insert(entry.iroh_endpoint_id);
            sibling_endpoints.insert(entry.iroh_endpoint_id);
            let selector = DeviceRouteSelector {
                account_id: identity.account_id(),
                device_id: entry.device_id,
                device_generation: entry.device_generation,
            };
            let route = match app.store().device_routes().selected_for_dial(
                &route_authority,
                selector,
                observed_now_ms,
            ) {
                Ok(selected) => Some(selected.route().clone()),
                Err(
                    hub_store::DeviceRouteStoreError::RouteUnavailable
                    | hub_store::DeviceRouteStoreError::RouteExpired { .. }
                    | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
                ) => None,
                Err(error) => {
                    tracing::warn!(device = ?entry.device_id, ?error, "account network: a sibling route row could not be read");
                    None
                }
            };
            let destination = match device_destination(entry.iroh_endpoint_id, route.as_ref()) {
                Ok(destination) => destination,
                Err(error) => {
                    tracing::warn!(device = ?entry.device_id, ?error, "account network: a sibling has no usable route");
                    continue;
                }
            };
            account_sync.push(AccountSyncRoute::new(
                identity.account_id(),
                entry.device_id,
                entry.device_generation,
                destination.clone(),
            ));
            manifest_refresh.insert(
                (
                    identity.account_id(),
                    entry.device_id,
                    entry.device_generation,
                ),
                ManifestRefreshRetryRoute::new(
                    identity.account_id(),
                    entry.device_id,
                    entry.device_generation,
                    destination,
                ),
            );
        }
    }
    for (key, route) in contact_refresh {
        manifest_refresh.insert(key, route);
    }

    let report = AccountNetworkRouteReport {
        delivery_routes: delivery.len() as u16,
        direct_only_peers,
        unresolved_delivery_peers,
        manifest_refresh_routes: manifest_refresh.len() as u16,
        unresolved_manifest_devices,
        account_sync_routes: account_sync.len() as u16,
        unresolved_account_sync_devices: unresolved_manifest_devices,
    };
    Ok(AccountNetworkRoutes {
        authority_manifest_id: manifest.manifest_id,
        delivery_peers,
        report,
        delivery,
        manifest_refresh,
        account_sync,
        known_endpoints,
        peer_endpoints,
        peer_reports,
        sibling_endpoints,
    })
}

pub(super) fn is_peer_card_authority_conflict(error: &hub_store::HubCardStoreError) -> bool {
    matches!(
        error,
        hub_store::HubCardStoreError::ManifestLineageConflicted
            | hub_store::HubCardStoreError::RouteGenerationConflicted { .. }
            | hub_store::HubCardStoreError::EndpointIdConflicted
            | hub_store::HubCardStoreError::DivergentHighWater
    )
}

pub(super) fn is_unresolved_contact_route(error: &DeliveryRetryRuntimeError) -> bool {
    use crate::DeliveryRetryError;
    use hub_store::PeerDestinationStoreError;

    matches!(
        error,
        DeliveryRetryRuntimeError::Delivery(
            DeliveryRetryError::PeerDestination(
                PeerDestinationStoreError::CurrentCardUnavailable
                    | PeerDestinationStoreError::CurrentAuthorityUnavailable
                    | PeerDestinationStoreError::RefreshRequired
                    | PeerDestinationStoreError::AuthorityMismatch
                    | PeerDestinationStoreError::RequiredCardNotCurrent
                    | PeerDestinationStoreError::SignerNotActive
                    | PeerDestinationStoreError::PreparedStateChanged
            ) | DeliveryRetryError::PeerRouteUnavailable
                | DeliveryRetryError::InvalidManifestRefreshContext
                | DeliveryRetryError::EndpointHints(_)
        )
    ) || matches!(
        error,
        DeliveryRetryRuntimeError::Delivery(DeliveryRetryError::HubCard(error))
            if is_peer_card_authority_conflict(error)
    )
}

pub(super) fn device_destination(
    endpoint_id: hub_core::ids::IrohEndpointId,
    route: Option<&hub_core::manifest::DeviceRouteEnvelope>,
) -> Result<IrohEndpointAddr, hub_net::EndpointHintError> {
    endpoint_addr_from_device_route(endpoint_id, route)
}
