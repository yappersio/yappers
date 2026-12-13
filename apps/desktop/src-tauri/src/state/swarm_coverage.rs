//! Test-only adapters. The parent module declaration is gated by `swarm-hooks`.
use super::DesktopState;
use hub_store::mailbox::receipt_intent::ReceiptPreference;

/// Read the same LIVE announcements as the channel list, before a viewer
/// has a dedicated media link to the publisher.
pub(crate) fn live_screens(
    state: &DesktopState,
    space: &str,
    channel: &str,
) -> Result<Vec<hub_app::StreamPeer>, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(space).map_err(|_| "invalid Space ID")?;
    let channel =
        super::scoped_spaces::parse_scoped_channel_id(channel).map_err(|_| "invalid channel ID")?;
    Ok(state
        .app
        .scoped_rooms()
        .voice_streamers(room, channel)
        .into_iter()
        .map(|(account_id, device_id)| hub_app::StreamPeer {
            account_id,
            device_id,
        })
        .collect())
}

/// Lets the probe compare signed history without guessing join timing.
pub fn history_evidence(state: &DesktopState, room: String) -> Result<serde_json::Value, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?;
    state
        .app
        .scoped_rooms()
        .swarm_history_evidence(room)
        .map_err(|e| e.to_string())
}

/// Read-only: the relationship lane events this device holds for `peer`, with every pair of
/// distinct events at one lane sequence reported as a fork.
pub fn relationship_lane_evidence(
    state: &DesktopState,
    peer: String,
) -> Result<serde_json::Value, String> {
    let peer = super::parse_account_id(&peer).map_err(|_| "invalid peer account ID".to_owned())?;
    let owner = state
        .app
        .store()
        .local_identity()
        .map_err(|error| error.to_string())?
        .ok_or("account missing")?
        .account_id();
    hub_app::swarm_hooks::relationship_lane_evidence(&state.app, owner, peer)
}

/// Signed relationship events authored by this process, a work counter for
/// the lifetime probe.
pub fn relationship_event_count(_state: &DesktopState) -> u64 {
    hub_app::swarm_hooks::relationship_event_count()
}

/// The per-store copies this process prepared for one delivery id.
pub fn delivery_copies(delivery: &str) -> Result<serde_json::Value, String> {
    hub_app::swarm_hooks::delivery_copies(delivery)
}

/// Read-only: the pending inbound friend-request slots this account holds.
pub fn pending_friend_requests(state: &DesktopState) -> Result<u64, String> {
    hub_app::swarm_hooks::pending_friend_requests(&state.app)
}

/// Sets the message-clock server estimate a clock-skew probe reads; `None`
/// clears it. Product builds derive the same value from the mailbox and relay.
pub fn set_message_clock_offset(state: &DesktopState, offset_ms: Option<i64>) {
    hub_app::swarm_hooks::set_message_clock_offset(&state.app, offset_ms);
}

/// Read-only: the active devices in this device's current peer-governance manifest for
/// `peer`, so a probe can wait for a restored device before asking through it.
pub fn peer_devices(state: &DesktopState, peer: String) -> Result<serde_json::Value, String> {
    let peer = super::parse_account_id(&peer).map_err(|_| "invalid peer account ID".to_owned())?;
    let account = state.event_account_id().ok_or("account missing")?;
    let (_snapshot, guard) = state
        .app
        .store()
        .peer_governance()
        .snapshot_with_guard(account, peer)
        .map_err(|error| error.to_string())?;
    let devices: Vec<_> = guard
        .current_manifest()
        .map(|manifest| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .map(|device| {
                    serde_json::json!({
                        "deviceId": super::encode_id(device.device_id.as_bytes()),
                        "deviceGeneration": device.device_generation,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(serde_json::json!({ "devices": devices }))
}

/// Multi-account Seeder: how many operations this account authored in the Space `room`, across
/// every scope this store knows of it (a serving-only app's count never grows).
pub fn own_operation_count(state: &DesktopState, room: String) -> Result<u64, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?;
    state
        .app
        .scoped_rooms()
        .swarm_own_operation_count(room)
        .map_err(|e| e.to_string())
}

/// Multi-account Seeder: when the Space `room`'s owed key rotation is due on this device, or
/// `None` when none is owed.
pub fn owed_rotation_due(state: &DesktopState, room: String) -> Result<Option<u64>, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?;
    state
        .app
        .scoped_rooms()
        .swarm_owed_rotation_due(room)
        .map_err(|e| e.to_string())
}

/// Multi-account Seeder: creates a passwordless account in `data_dir` without the network and
/// closes it again, as an account the probe then seeds from while it is not in use.
pub async fn create_closed_account(data_dir: std::path::PathBuf) -> Result<(), String> {
    let state = DesktopState::open_with_network_progress(Some(&data_dir), None, None)
        .map_err(|e| format!("{e:?}"))?;
    state
        .create_account_with_password(None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    Ok(())
}

/// Reads the admitted create's signed time without walking its channel or members.
pub fn space_message_time(
    state: &DesktopState,
    room: String,
    operation: String,
) -> Result<Option<u64>, String> {
    use super::scoped_spaces::{parse_scoped_operation_id, parse_scoped_room_id};
    let room = parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?;
    let operation = parse_scoped_operation_id(&operation).map_err(|_| "invalid operation ID")?;
    state
        .app
        .scoped_rooms()
        .swarm_message_created_at(room, operation)
        .map_err(|e| e.to_string())
}

/// Space flood #1: the channel-object bytes of `account`'s in `channel` this
/// device retains.
pub fn space_object_budget(
    state: &DesktopState,
    room: String,
    channel: String,
    account: String,
) -> Result<u64, String> {
    use super::scoped_spaces::{
        parse_scoped_account_id, parse_scoped_channel_id, parse_scoped_room_id,
    };
    state
        .app
        .scoped_rooms()
        .swarm_object_budget(
            parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?,
            parse_scoped_channel_id(&channel).map_err(|_| "invalid channel ID")?,
            parse_scoped_account_id(&account).map_err(|_| "invalid account ID")?,
        )
        .map_err(|e| e.to_string())
}

/// Signed causal evidence; the orchestrator independently judges its own rule writes.
pub fn word_filter_position(
    state: &DesktopState,
    room: String,
    revision: String,
) -> Result<serde_json::Value, String> {
    use super::scoped_spaces::{parse_scoped_operation_id, parse_scoped_room_id};
    state
        .app
        .scoped_rooms()
        .swarm_word_filter_position(
            parse_scoped_room_id(&room).map_err(|_| "invalid Space ID")?,
            parse_scoped_operation_id(&revision).map_err(|_| "invalid revision ID")?,
        )
        .map_err(|e| e.to_string())
}

/// Uses the real policy repository; returns the previous choice for cleanup.
pub fn receipt_preference(state: &DesktopState, enabled: Option<bool>) -> Result<bool, String> {
    let store = state.app.store();
    let account = store
        .local_identity()
        .map_err(|e| e.to_string())?
        .ok_or("account missing")?
        .account_id();
    let repo = store.mailbox();
    let previous = repo
        .receipt_preference(account)
        .map_err(|e| e.to_string())?
        == ReceiptPreference::Enabled;
    if let Some(enabled) = enabled {
        repo.set_receipt_preference(
            account,
            if enabled {
                ReceiptPreference::Enabled
            } else {
                ReceiptPreference::Disabled
            },
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(previous)
}

/// Test-only targeted session demand, without copying the hidden-Space policy.
pub async fn ensure_space_session(
    state: &DesktopState,
    room: String,
    peer: String,
) -> Result<bool, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(&room)
        .map_err(|_| "invalid space ID".to_owned())?;
    let peer = super::parse_account_id(&peer).map_err(|_| "invalid peer account ID".to_owned())?;
    let sessions = state
        .network
        .lock()
        .await
        .scoped_sessions(
            state.app.clone(),
            hub_app::AccountNetworkSupervisorError::Stopped,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(sessions.swarm_ensure_session(room, peer).await)
}

/// Arrange directory-before-governance arrival through the real signed account writer.
pub async fn directory_left_fixture(
    state: &DesktopState,
    space: String,
) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(&space).map_err(|_| "invalid Space ID")?;
    let device = state
        .bind_device_for_write(
            super::DesktopStateError::DeviceUnlock,
            super::scoped_spaces::scoped_stale_binding,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    let incarnation = state.app.scoped_rooms().swarm_directory_left(
        device.signing_device(),
        room,
        hub_core::time::unix_now_ms_saturating(),
    )?;
    Ok(serde_json::json!({"membershipOperationId":super::encode_id(incarnation.as_bytes())}))
}

/// Read-only view of the actual relay plan, not a reimplementation of trust policy.
pub fn effective_space_relays(state: &DesktopState) -> Result<Vec<String>, String> {
    hub_app::swarm_hooks::effective_space_relays(&state.app, &state.relay_settings.choice())
}

/// Validate the orchestrator's local capability before constructing any synthetic token.
fn local_push_key(state: &DesktopState) -> Result<hub_net::push::PushGatewayDescriptor, String> {
    use sha2::{Digest, Sha256};
    #[derive(serde::Deserialize)]
    struct Cap {
        address: std::net::SocketAddr,
        key: [u8; 32],
        catalog_hash: String,
    }
    if std::env::var("HUB_SWARM_MAILBOX_MODE").as_deref() != Ok("local") {
        return Err("synthetic_push_local_only".into());
    }
    let cap: Cap = serde_json::from_str(
        &std::env::var("HUB_SWARM_PUSH_LOCAL").map_err(|_| "synthetic_push_local_only")?,
    )
    .map_err(|_| "invalid push capability")?;
    if !cap.address.ip().is_loopback() || cap.key == [0; 32] {
        return Err("invalid local gateway".into());
    }
    let bytes = std::fs::read(std::env::var("HUB_MAILBOX_CATALOG").map_err(|_| "missing catalog")?)
        .map_err(|e| e.to_string())?;
    if data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes)) != cap.catalog_hash {
        return Err("catalog changed".into());
    }
    let sources =
        hub_app::mailbox::configuration::catalog::decode(&bytes).map_err(|e| e.to_string())?;
    let expected = hub_app::mailbox::configuration::catalog::compile(sources.as_slice())
        .map_err(|e| e.to_string())?;
    let current = state.app.mailbox_catalog().map_err(|e| e.to_string())?;
    if current.fingerprint() != expected.catalog.fingerprint() || sources.len() != 2 {
        return Err("active catalog differs from run-owned stores".into());
    }
    if hub_net::push::YAPPERS_PUSH_GATEWAYS
        .iter()
        .any(|gateway| gateway.public_key.as_bytes() == &cap.key)
    {
        return Err("synthetic tokens cannot use production gateway keys".into());
    }
    let public_key = hub_core::wire::X25519PublicKey::from_bytes(cap.key);
    Ok(hub_net::push::PushGatewayDescriptor {
        public_key,
        key_id: hub_crypto::push::push_gateway_key_id(public_key),
    })
}
/// Drives the production registration actor with only the native token callback substituted.
pub async fn push_test_register(
    state: &DesktopState,
    token: Option<Vec<u8>>,
) -> Result<(), String> {
    use hub_app::push_registration::*;
    use hub_core::{bounded::BoundedBytes, push::*, wire::WireVersion};
    use std::{io, sync::Arc};
    let gateway = local_push_key(state)?;
    let (_, _, network) = state.push_network_context().await;
    let network = network.ok_or("network unavailable")?;
    struct Storage(std::path::PathBuf);
    impl PushSettingsStorage for Storage {
        fn load(&self) -> io::Result<Option<Vec<u8>>> {
            match std::fs::read(&self.0) {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }
        fn save(&self, b: &[u8]) -> io::Result<()> {
            std::fs::write(&self.0, b)
        }
    }
    struct Host {
        network: PushNetwork,
        gateway: hub_net::push::PushGatewayDescriptor,
        actor: Arc<PushRegistration>,
        token: Option<PushRegistrationPlain>,
    }
    impl PushHost for Host {
        fn native_enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>> {
            Box::pin(async {
                if let Some(token) = &self.token {
                    self.actor
                        .token_updated(token.clone())
                        .map_err(|_| PushAttemptError::Retry)?;
                }
                Ok(())
            })
        }
        fn native_disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
            Box::pin(async { Ok(()) })
        }
        fn register(
            &self,
            tokens: Option<PushRegistrationPlain>,
            at: u64,
        ) -> PushFuture<'_, Result<Option<LastPushRegistration>, PushAttemptError>> {
            Box::pin(async move {
                self.network
                    .register_with_gateways(tokens, at, &[self.gateway])
                    .await
            })
        }
        fn changed(&self, _: PushSnapshot) {}
    }
    let enabled = token.is_some();
    let token = token
        .map(|token| {
            Ok::<_, String>(PushRegistrationPlain {
                version: WireVersion::new(),
                platform: PushPlatform::FCM,
                environment: PushEnvironment::SANDBOX,
                token: BoundedBytes::new(token).map_err(|e| e.to_string())?,
                voip_token: None,
                created_at_ms: hub_core::time::unix_now_ms_saturating(),
                ext: PushRegistrationPlainExt::default(),
            })
        })
        .transpose()?;
    let actor = Arc::new(
        PushRegistration::open(
            Arc::new(Storage(state.app.store().data_dir().join("swarm-push.bin"))),
            true,
            false,
            Some(true),
        )
        .map_err(|e| e.to_string())?,
    );
    actor.start(false, true).map_err(|e| e.to_string())?;
    actor.set_choice(enabled).map_err(|e| e.to_string())?;
    if let Some(token) = &token {
        actor
            .token_updated(token.clone())
            .map_err(|e| e.to_string())?;
    }
    let host = Host {
        network,
        gateway,
        actor: actor.clone(),
        token,
    };
    tokio::select! {
        result=actor.run(&host)=>result.map_err(|e|e.to_string()),
        result=async {
            let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(30);
            loop {
                let state=actor.snapshot().state;
                if (enabled && state==PushState::Registered) || (!enabled && state==PushState::Off) {return Ok(());}
                if tokio::time::Instant::now()>=deadline {return Err("registration did not settle".into());}
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }=>result,
    }
}
/// Uses the same fetch owner as the native wake callback, without its platform dispatch gate.
pub async fn push_test_wake(state: &DesktopState) -> Result<(), String> {
    local_push_key(state)?;
    let (_, _, network) = state.push_network_context().await;
    let outcome = network
        .ok_or("network unavailable")?
        .handle_push_wake(
            hub_core::push::PushWakeClass::MESSAGE,
            std::time::Duration::from_secs(8),
        )
        .await;
    if outcome.timed_out {
        Err("wake timed out".into())
    } else {
        Ok(())
    }
}

/// The normal export path after its picker, restricted by its existing destination admission.
pub async fn backup_export(
    state: &DesktopState,
    account: String,
    path: &std::path::Path,
    password: Option<String>,
) -> Result<(), String> {
    let documents: Vec<_> = [
        "appearance",
        "notifications",
        "notification-levels",
        "interface-sounds",
        "idle-lock",
        "link-policy",
    ]
    .iter()
    .map(|key| serde_json::json!({"key":key,"value":"{}"}))
    .collect();
    let input=serde_json::from_value(serde_json::json!({"accountId":account,"language":"en","theme":"default","documents":documents,"spaces":[]})).map_err(|e|e.to_string())?;
    let prepared = state
        .prepare_desktop_account_export(input)
        .await
        .map_err(|e| e.code.to_owned())?;
    state
        .save_desktop_account_export(prepared, Some(path), password.map(zeroize::Zeroizing::new))
        .await
        .map_err(|e| e.code.to_owned())?;
    Ok(())
}
/// How many of the stores this device's account enrolled with hold this device's recovery
/// record, confirmed by the store: what a restore from the words reads when no friend answers.
pub fn recovery_published(state: &DesktopState) -> Result<serde_json::Value, String> {
    let identity = state
        .app
        .store()
        .local_identity()
        .map_err(|error| error.to_string())?
        .ok_or("no account")?;
    let account = identity.account_id();
    let mailbox = state.app.store().mailbox();
    let stores = mailbox
        .owned_store_headers(account)
        .map_err(|error| error.to_string())?
        .stores;
    let mut published = 0;
    for store in &stores {
        let job = hub_store::mailbox::restore::publication_job(
            account,
            identity.device_id(),
            identity.device_generation(),
            *store,
            hub_core::mailbox::records::RecordKind::RECOVERY,
        );
        if mailbox
            .current_publication(account, job)
            .map_err(|error| error.to_string())?
            .is_some_and(|record| record.published())
        {
            published += 1;
        }
    }
    Ok(serde_json::json!({"stores": stores.len(), "published": published}))
}
/// Stage the picked file through the normal restore binding and signature checks.
pub async fn restore_file(
    state: &DesktopState,
    account: String,
    path: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let binding = state
        .prepare_restore_backup(account)
        .await
        .map_err(|e| e.code.to_owned())?;
    let result = state
        .stage_restore_backup(binding, path)
        .await
        .map_err(|e| e.code.to_owned())?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}
/// Finish only after the caller has verified the restored frontend preference capture.
pub async fn restore_finish(
    state: &DesktopState,
    account: String,
    hash: String,
) -> Result<(), String> {
    state
        .finish_backup_import(account, hash)
        .await
        .map_err(|e| e.code.to_owned())
}

/// ADR 0062 attack drill: signs, as this device, a record dated `created_at_ms` -- a channel
/// post (`kind` "post", `target` the channel) or a kick (`kind` "kick", `target` the subject
/// account) -- as a thief holding a removed device would, with whatever date it chooses. A
/// thief signs no ownership offer: that needs the account root (ADR 0063 F7).
pub async fn backdated_record(
    state: &DesktopState,
    kind: String,
    space: String,
    target: String,
    created_at_ms: u64,
) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(&space).map_err(|_| "invalid Space ID")?;
    let device = state
        .bind_device_for_write(
            super::DesktopStateError::DeviceUnlock,
            super::scoped_spaces::scoped_stale_binding,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    let rooms = state.app.scoped_rooms();
    // ADR 0062 round 3: governance signed as a thief's modified client would, under the newest
    // manifest that still lists this removed device, whatever this device's evaluator says.
    hub_app::set_swarm_hooks_historical_signer(kind != "post");
    let sign = || -> Result<_, String> {
        Ok(match kind.as_str() {
            "post" => {
                let channel = super::scoped_spaces::parse_scoped_channel_id(&target)
                    .map_err(|_| "invalid channel ID")?;
                rooms
                    .send_text(
                        device.signing_device(),
                        room,
                        channel,
                        "backdated [n:dead00000001]",
                        created_at_ms,
                    )
                    .map_err(|e| format!("{e:?}"))?
                    .operation_id
            }
            "kick" => {
                let subject = super::parse_account_id(&target).map_err(|_| "invalid account ID")?;
                rooms
                    .kick_member(device.signing_device(), room, subject, created_at_ms)
                    .map_err(|e| format!("{e:?}"))?
            }
            _ => return Err("unknown backdated kind".to_owned()),
        })
    };
    let operation = sign();
    hub_app::set_swarm_hooks_historical_signer(false);
    let operation = operation?;
    let operations = rooms
        .swarm_export_space_operations(room, operation)
        .map_err(|e| format!("{e:?}"))?;
    Ok(serde_json::json!({
        "operationId": super::encode_id(operation.as_bytes()),
        "operations": operations,
    }))
}

/// Intensive run only: the Space's newest effective governance checkpoint on
/// this device and the state root it recomputed, or nulls before the first.
pub fn space_checkpoint(state: &DesktopState, space: &str) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(space).map_err(|error| format!("{error:?}"))?;
    let newest = state
        .app
        .scoped_rooms()
        .swarm_newest_checkpoint(room)
        .map_err(|error| format!("{error:?}"))?;
    Ok(match newest {
        Some((operation, root)) => {
            serde_json::json!({ "checkpointId": operation, "stateRoot": root })
        }
        None => serde_json::json!({ "checkpointId": null, "stateRoot": null }),
    })
}

/// Coverage only: the evaluator's view of one join link, including the
/// critical mirror-role field the intake refuses.
pub fn join_link_state(
    state: &DesktopState,
    space: &str,
    link_operation_id: &str,
    now_ms: u64,
) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(space).map_err(|error| format!("{error:?}"))?;
    let link = super::scoped_spaces::parse_scoped_operation_id(link_operation_id)
        .map_err(|error| format!("{error:?}"))?;
    state
        .app
        .scoped_rooms()
        .swarm_join_link_state(room, link, now_ms)
        .map_err(|error| format!("{error:?}"))
}

/// Coverage only: removes one downloaded file's local custody exactly as the
/// Downloads window's Remove does, capturing the active device binding here.
pub async fn remove_download(
    state: &DesktopState,
    target: serde_json::Value,
    expected: serde_json::Value,
) -> Result<serde_json::Value, String> {
    // The bot sends `{ "dm": [peer, delivery, content] }` or
    // `{ "space": [space, channel, create, origin] }`, all hex ids.
    let (space, parts) = match target.get("space").and_then(serde_json::Value::as_array) {
        Some(parts) => (true, parts),
        None => (
            false,
            target
                .get("dm")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| "download target shape".to_owned())?,
        ),
    };
    let part = |index: usize| {
        parts
            .get(index)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "download target shape".to_owned())
    };
    let target = if space {
        hub_app::downloads::DownloadTarget::Space(
            super::scoped_spaces::parse_scoped_room_id(part(0)?)
                .map_err(|error| format!("{error:?}"))?,
            super::scoped_spaces::parse_scoped_channel_id(part(1)?)
                .map_err(|error| format!("{error:?}"))?,
            super::scoped_spaces::parse_scoped_operation_id(part(2)?)
                .map_err(|error| format!("{error:?}"))?,
            super::scoped_spaces::parse_scoped_operation_id(part(3)?)
                .map_err(|error| format!("{error:?}"))?,
        )
    } else {
        hub_app::downloads::DownloadTarget::Dm(
            super::parse_account_id(part(0)?).map_err(|error| format!("{error:?}"))?,
            super::parse_delivery_id(part(1)?).map_err(|error| format!("{error:?}"))?,
            super::dm_attachments::parse_content_id(part(2)?)
                .map_err(|error| format!("{error:?}"))?,
        )
    };
    let expected: super::attachment_safety::ReceivedAttachmentExpectedMetadata =
        serde_json::from_value(expected).map_err(|error| error.to_string())?;
    let context = state
        .capture_network_operation_context(super::DesktopStateError::StateUnavailable)
        .await
        .map_err(|error| format!("{error:?}"))?;
    let binding = super::LocalDeviceBinding::from_context(context);
    state
        .remove_download(binding, target, expected, true)
        .await
        .map_err(str::to_owned)?;
    Ok(serde_json::json!({"removed": true}))
}

/// ADR 0062 round 3: admits `operations` (hex canonical bytes, from `backdated_record` or
/// `export_channel_records`) into `space` as if a session peer had relayed them, with the
/// channel `objects` the messages among them need.
pub fn relay_operations(
    state: &DesktopState,
    space: String,
    operations: Vec<String>,
    objects: Vec<String>,
) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(&space).map_err(|_| "invalid Space ID")?;
    state
        .app
        .scoped_rooms()
        .swarm_relay_operations(room, &operations, &objects)
        .map_err(|e| format!("{e:?}"))
}

/// ADR 0066 coverage (rank 57): this device's records `operations` (hex ids) in `channel`'s
/// channel scope or its own writer lane there, with their channel objects, for another device
/// to relay ([`relay_operations`]).
pub fn export_channel_records(
    state: &DesktopState,
    space: String,
    channel: String,
    operations: Vec<String>,
) -> Result<serde_json::Value, String> {
    let room =
        super::scoped_spaces::parse_scoped_room_id(&space).map_err(|_| "invalid Space ID")?;
    let channel = super::scoped_spaces::parse_scoped_channel_id(&channel)
        .map_err(|_| "invalid channel ID")?;
    let ids = operations
        .iter()
        .map(|id| super::scoped_spaces::parse_scoped_operation_id(id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid operation ID")?;
    let (operations, objects) = state
        .app
        .scoped_rooms()
        .swarm_export_channel_records(room, channel, &ids)
        .map_err(|e| format!("{e:?}"))?;
    Ok(serde_json::json!({ "operations": operations, "objects": objects }))
}

/// A Space id as the commands parse it.
pub fn parse_room(space_id: &str) -> Result<hub_core::ids::RoomId, String> {
    super::scoped_spaces::parse_scoped_room_id(space_id).map_err(|error| format!("{error:?}"))
}

/// The binding the app's Storage and cache commands carry: this device's current session, as
/// the webview reads it before it asks.
pub async fn local_binding(state: &DesktopState) -> Result<super::LocalDeviceBinding, String> {
    let context = state
        .capture_network_operation_context(super::DesktopStateError::StateUnavailable)
        .await
        .map_err(|error| format!("{error:?}"))?;
    Ok(super::LocalDeviceBinding::from_context(context))
}

/// How many times this process asked a preview service for a link it sends
/// (`DesktopState::fetch_outgoing_link_preview`), and the last url it asked for. A reader that
/// only shows an embedded preview never moves it.
static LINK_PREVIEW_FETCHES: std::sync::Mutex<(u64, Option<String>)> =
    std::sync::Mutex::new((0, None));

pub(super) fn note_link_preview_fetch(url: &str) {
    let mut fetches = LINK_PREVIEW_FETCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fetches.0 += 1;
    fetches.1 = Some(url.to_owned());
}

/// Rank 78: the preview fetches this process made, and, for `url`, what each of this account's
/// preview hosts answers when asked directly (an outcome byte, or the error that ended the ask:
/// a host without the service refuses the protocol).
pub async fn link_preview_probe(
    state: &DesktopState,
    url: Option<String>,
) -> Result<serde_json::Value, String> {
    let (fetches, last) = LINK_PREVIEW_FETCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut answer = serde_json::json!({
        "fetches": fetches,
        "lastUrl": last,
        "settings": state.link_previews_get(),
    });
    if let Some(url) = url {
        let endpoint = {
            state.open_network_content().await;
            let mut network = state.network.lock().await;
            network
                .account_endpoint(std::sync::Arc::clone(&state.app))
                .await
                .map_err(|error| format!("{error:?}"))?
        };
        let hosts = state.app.link_preview_hosts();
        let answers = hub_app::probe_link_preview_hosts(&endpoint, &hosts, &url).await;
        answer["hosts"] = serde_json::json!(hosts.len());
        answer["answers"] = answers
            .into_iter()
            .map(|answer| match answer {
                Ok(outcome) => serde_json::json!({"outcome": outcome}),
                Err(error) => serde_json::json!({"error": error}),
            })
            .collect();
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    #[test]
    fn adapters_are_in_feature_gated_modules() {
        let state = include_str!("../state.rs");
        assert!(
            state
                .lines()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|lines| lines
                    == [
                        r#"#[cfg(feature = "swarm-hooks")]"#,
                        "pub(crate) mod swarm_coverage;"
                    ])
        );
        let root = include_str!("../lib.rs");
        assert!(
            root.lines()
                .collect::<Vec<_>>()
                .windows(3)
                .any(|lines| lines
                    == [
                        r#"#[cfg(feature = "swarm-hooks")]"#,
                        "#[doc(hidden)]",
                        "pub mod swarm_hooks;"
                    ])
        );
    }
}
