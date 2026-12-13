//! Test-only adapters for the 0.0.2 coverage probes: friend safety words, the
//! join-link version and mirror-role shapes, a webxdc bundle a probe can
//! share and open without a webview, the per-bot clock offset and the
//! attachment download throttle. Every function here is reached only through
//! `--coverage` on a swarm build.

use std::io::{Cursor, Write};

use serde_json::{Value, json};

use super::DesktopState;
use crate::state::attachment_safety::{
    ReceivedAttachmentExpectedMetadata, ReceivedAttachmentFetchPurpose,
};
use crate::state::webxdc::WebxdcHostError;

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

/// Moves this bot's wall clock by `offset_ms` (negative moves it back).
pub fn set_clock_offset(offset_ms: i64) {
    hub_core::time::set_swarm_clock_offset_ms(offset_ms);
}

/// ADR 0066 coverage: signs this bot's next records at `at_ms` -- the clock
/// offset that makes its clock read `at_ms` now -- or, for `None`, on its
/// own clock again. A stale device's backdated record is what a probe needs
/// it for; the product never reaches it.
pub fn sign_at(at_ms: Option<u64>) {
    let offset = at_ms.map_or(0, |at_ms| {
        // The system clock itself, not one the current offset moved.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i128);
        i64::try_from(i128::from(at_ms) - now).unwrap_or(0)
    });
    hub_core::time::set_swarm_clock_offset_ms(offset);
}

/// Slows every blob download by `delay_ms` per `step_bytes` received.
pub fn set_attachment_throttle(step_bytes: u64, delay_ms: u64) {
    hub_net::swarm_hooks::set_attachment_throttle(step_bytes, delay_ms);
}

fn account_id(state: &DesktopState) -> Result<hub_core::ids::AccountId, String> {
    state
        .app()
        .store()
        .local_identity()
        .map_err(|error| error.to_string())?
        .map(|identity| identity.account_id())
        .ok_or_else(|| "local_identity_unavailable".to_owned())
}

/// The two safety rows a friend's profile shows and this device's local mark.
pub fn friend_safety_words(state: &DesktopState, peer: &str) -> Result<Value, String> {
    let peer = crate::state::parse_account_id(peer).map_err(|_| "invalid_account_id")?;
    let status = hub_app::run_store_work(|| {
        let local = account_id(state)?;
        state
            .app()
            .friend_safety_status(local, peer)
            .map_err(|error| error.to_string())
    })?;
    Ok(json!({
        "ownWords": status.own_words,
        "peerWords": status.peer_words,
        "verified": status.verified,
    }))
}

/// Marks the pair verified on this device only, as the friend profile does.
pub fn set_friend_safety_verified(
    state: &DesktopState,
    peer: &str,
    verified: bool,
) -> Result<Value, String> {
    let peer = crate::state::parse_account_id(peer).map_err(|_| "invalid_account_id")?;
    let status = hub_app::run_store_work(|| {
        let local = account_id(state)?;
        state
            .app()
            .set_friend_safety_verified(
                local,
                peer,
                verified,
                hub_core::time::unix_now_ms_saturating(),
            )
            .map_err(|error| error.to_string())
    })?;
    Ok(json!({
        "ownWords": status.own_words,
        "peerWords": status.peer_words,
        "verified": status.verified,
    }))
}

/// A small valid `.xdc` a probe can share. `kind` `"min_api_2"` carries the
/// `[yappers]` gate that asks for a newer host; `"plain"` carries none.
pub fn webxdc_probe_bundle(kind: &str) -> Result<Vec<u8>, String> {
    let (manifest, page) = match kind {
        "plain" => (
            "name = \"Coverage Yapp\"\n",
            "<!doctype html><title>Coverage Yapp</title>",
        ),
        "plain_v2" => (
            "name = \"Coverage Yapp v2\"\n",
            "<!doctype html><title>Coverage Yapp v2</title>",
        ),
        "min_api_2" => (
            "name = \"Coverage Yapp\"\n[yappers]\nmin_api = 2\n",
            "<!doctype html><title>Coverage Yapp</title>",
        ),
        other => return Err(format!("unknown bundle kind {other}")),
    };
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer
        .start_file("index.html", options)
        .map_err(|error| error.to_string())?;
    writer
        .write_all(page.as_bytes())
        .map_err(|error| error.to_string())?;
    writer
        .start_file("manifest.toml", options)
        .map_err(|error| error.to_string())?;
    writer
        .write_all(manifest.as_bytes())
        .map_err(|error| error.to_string())?;
    writer
        .finish()
        .map(|cursor| cursor.into_inner())
        .map_err(|error| error.to_string())
}

/// Sets an app room's app from one of the probe bundles, as
/// `webxdc_set_channel_app` does without the webview.
#[cfg(feature = "gui")]
pub async fn webxdc_set_room_app_bundle(
    state: &DesktopState,
    space: &str,
    channel: &str,
    kind: &str,
    reset: bool,
) -> Result<Value, String> {
    let bundle = webxdc_probe_bundle(kind)?;
    let summary = crate::webxdc::probe_summary(&bundle)?;
    let operation = state
        .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
            room_id: space,
            channel_id: channel,
            file_name: "coverage.xdc".to_owned(),
            bundle,
            name: summary.0,
            icon_hash: summary.1,
            reset_state: reset,
        })
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    Ok(json!({
        "pinOperationId": operation,
        "bundleHash": hex(&summary.2),
    }))
}

/// Sends `bundle` as a DM mini app, as `webxdc_send_instance` does without
/// the webview.
#[cfg(feature = "gui")]
pub async fn webxdc_send_dm_app(
    state: &DesktopState,
    peer: &str,
    bundle: Vec<u8>,
) -> Result<Value, String> {
    let summary = crate::webxdc::probe_summary(&bundle)?;
    let (instance, delivery) = state
        .dm_send_app(
            peer.to_owned(),
            "coverage.xdc".to_owned(),
            bundle,
            summary.0,
            summary.1,
            summary.2,
        )
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    Ok(json!({
        "instance": instance,
        "deliveryId": delivery.delivery_id(),
        "packetId": delivery.packet_id(),
        "bundleHash": hex(&summary.2),
    }))
}

fn webxdc_error(error: WebxdcHostError) -> String {
    match error {
        WebxdcHostError::BundleUnavailable => "webxdc_bundle_missing",
        WebxdcHostError::BundleMismatch => "webxdc_bundle_mismatch",
        WebxdcHostError::BundleChanged => "webxdc_bundle_changed",
        WebxdcHostError::NoChat => "webxdc_draft_no_chat",
        WebxdcHostError::BundleTooLarge => "webxdc_bundle_too_large",
        WebxdcHostError::InstanceUnavailable => "webxdc_instance_missing",
        WebxdcHostError::DeviceUnavailable => "device_unlock_required",
        WebxdcHostError::Stale => "state_unavailable",
        WebxdcHostError::Storage | WebxdcHostError::Corrupt => "webxdc_storage_unavailable",
        WebxdcHostError::StateUnavailable => "state_unavailable",
        WebxdcHostError::WaitingForState => "webxdc_waiting_for_state",
        WebxdcHostError::NeedsNewerApp => "webxdc_needs_newer_app",
    }
    .to_owned()
}

fn parse_expected_hash(value: Option<&str>) -> Result<Option<[u8; 32]>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| "webxdc_invalid_request".to_owned())?;
    bytes
        .try_into()
        .map(Some)
        .map_err(|_| "webxdc_invalid_request".to_owned())
}

/// Resolves the instance a probe names and runs the same bundle verification
/// `webxdc_open` does. `instance` is a DM or channel handle; `operationId` +
/// `spaceId` + `channelId` names a channel app; `spaceId` + `channelId` alone
/// names an app room.
#[cfg(feature = "gui")]
pub async fn webxdc_open_probe(state: &DesktopState, args: &Value) -> Result<Value, String> {
    let instance = if let Some(instance) = args["instance"].as_str() {
        instance.to_owned()
    } else if let (Some(space), Some(channel), Some(operation)) = (
        args["spaceId"].as_str(),
        args["channelId"].as_str(),
        args["operationId"].as_str(),
    ) {
        state
            .webxdc_channel_instance(space, channel, operation)
            .await
            .map_err(|error| {
                crate::command_error::CommandError::from(error)
                    .code()
                    .to_owned()
            })?
            .ok_or_else(|| "webxdc_instance_missing".to_owned())?
            .instance_hex()
    } else if let (Some(space), Some(channel)) =
        (args["spaceId"].as_str(), args["channelId"].as_str())
    {
        state
            .webxdc_app_room(space, channel)
            .await
            .map_err(|error| {
                crate::command_error::CommandError::from(error)
                    .code()
                    .to_owned()
            })?
            .instance
            .ok_or_else(|| "webxdc_instance_missing".to_owned())?
            .instance_hex()
    } else {
        return Err("webxdc_invalid_request".to_owned());
    };
    let expected = parse_expected_hash(args["expectedBundleHash"].as_str())?;
    let prepared = state
        .webxdc_storage_open(&instance, expected)
        .await
        .map_err(webxdc_error)?;
    crate::webxdc::probe_verify_bundle(&prepared.bundle)?;
    Ok(json!({
        "ok": true,
        "instance": instance,
        "bytes": prepared.bundle.len(),
        "canWrite": prepared.can_write,
        "bundleHash": hex(&hub_core::webxdc::app_bundle_hash(&prepared.bundle)),
    }))
}

/// The stored instance record a probe needs to fetch or inspect a DM bundle.
pub fn webxdc_instance_info(state: &DesktopState, instance: &str) -> Result<Value, String> {
    let account = state
        .event_account_id()
        .ok_or_else(|| "state_unavailable".to_owned())?;
    let record = state
        .webxdc_instance(account, instance)
        .map_err(webxdc_error)?
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    Ok(json!({
        "instance": record.instance_hex(),
        "context": match record.context() {
            hub_store::WebxdcContext::Dm => "dm",
            hub_store::WebxdcContext::Channel => "channel",
            hub_store::WebxdcContext::AppRoom => "app_room",
        },
        "bundleHash": hex(&record.bundle_hash),
        "fileName": record.bundle.file_name,
        "plaintextBytes": record.bundle.plaintext_bytes,
        "contentId": crate::state::encode_id(record.bundle.content_id.as_bytes()),
        "deliveryId": record
            .dm_delivery()
            .map(|delivery| crate::state::encode_id(delivery.as_bytes())),
        "peer": record
            .dm_peer()
            .map(|peer| crate::state::encode_id(peer.as_bytes())),
    }))
}

/// Finds the DM instance this device holds for `peer` whose message named
/// `bundle_hash`, as the receiver's conversation would.
pub fn webxdc_find_dm_instance(
    state: &DesktopState,
    peer: &str,
    bundle_hash: &str,
) -> Result<Value, String> {
    let account = state
        .event_account_id()
        .ok_or_else(|| "state_unavailable".to_owned())?;
    let peer = crate::state::parse_account_id(peer).map_err(|_| "invalid_account_id")?;
    let expected = data_encoding::HEXLOWER
        .decode(bundle_hash.as_bytes())
        .map_err(|_| "webxdc_invalid_request")?;
    let expected: [u8; 32] = expected
        .try_into()
        .map_err(|_| "webxdc_invalid_request".to_owned())?;
    let found = state
        .webxdc_instances(account)
        .map_err(webxdc_error)?
        .into_iter()
        .find(|record| record.dm_peer() == Some(peer) && record.bundle_hash == expected)
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    Ok(json!({"instance": found.instance_hex()}))
}

/// Fetches a DM mini app's bundle as the receiver's open would, then leaves
/// the instance ready for [`webxdc_open_probe`].
pub async fn webxdc_fetch_dm_bundle(state: &DesktopState, instance: &str) -> Result<Value, String> {
    let account = state
        .event_account_id()
        .ok_or_else(|| "state_unavailable".to_owned())?;
    let record = state
        .webxdc_instance(account, instance)
        .map_err(webxdc_error)?
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let peer = record
        .dm_peer()
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let delivery = record
        .dm_delivery()
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let metadata = ReceivedAttachmentExpectedMetadata {
        file_name: record.bundle.file_name.clone(),
        media_type: record.bundle.media_type.clone(),
        plaintext_bytes: record.bundle.plaintext_bytes,
    };
    state
        .dm_fetch_attachment(
            crate::state::encode_id(peer.as_bytes()),
            crate::state::encode_id(delivery.as_bytes()),
            crate::state::encode_id(record.bundle.content_id.as_bytes()),
            ReceivedAttachmentFetchPurpose::Manual,
            metadata,
        )
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    Ok(json!({"fetched": true}))
}

/// Fetches a channel Yapp's bundle attachment (the message `operation` posted) as the
/// viewer's open would, so its receiver can verify the bytes.
pub async fn webxdc_fetch_channel_bundle(
    state: &DesktopState,
    space: &str,
    channel: &str,
    operation: &str,
) -> Result<Value, String> {
    let code = |error: crate::state::DesktopStateError| {
        crate::command_error::CommandError::from(error)
            .code()
            .to_owned()
    };
    let record = state
        .webxdc_channel_instance(space, channel, operation)
        .await
        .map_err(code)?
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let hub_store::WebxdcPlace::Channel {
        create_operation_id,
        bundle_origin,
        ..
    } = record.place
    else {
        return Err("webxdc_instance_missing".to_owned());
    };
    let metadata = ReceivedAttachmentExpectedMetadata {
        file_name: record.bundle.file_name.clone(),
        media_type: record.bundle.media_type.clone(),
        plaintext_bytes: record.bundle.plaintext_bytes,
    };
    let response = state
        .scoped_fetch_attachment(
            space.to_owned(),
            channel.to_owned(),
            crate::state::encode_id(create_operation_id.as_bytes()),
            crate::state::encode_id(bundle_origin.as_bytes()),
            ReceivedAttachmentFetchPurpose::Manual,
            metadata,
        )
        .await
        .map_err(code)?;
    serde_json::to_value(response).map_err(|error| error.to_string())
}

/// Fetches an app room's pinned bundle attachment as the viewer's open
/// would, so its receiver can verify the bytes.
pub async fn webxdc_fetch_room_bundle(
    state: &DesktopState,
    space: &str,
    channel: &str,
) -> Result<Value, String> {
    let view = state
        .webxdc_app_room(space, channel)
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    let record = view
        .instance
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let hub_store::WebxdcPlace::AppRoom {
        bundle_create,
        bundle_origin,
        ..
    } = record.place
    else {
        return Err("webxdc_instance_missing".to_owned());
    };
    let metadata = ReceivedAttachmentExpectedMetadata {
        file_name: record.bundle.file_name.clone(),
        media_type: record.bundle.media_type.clone(),
        plaintext_bytes: record.bundle.plaintext_bytes,
    };
    let response = state
        .scoped_fetch_attachment(
            space.to_owned(),
            channel.to_owned(),
            crate::state::encode_id(bundle_create.as_bytes()),
            crate::state::encode_id(bundle_origin.as_bytes()),
            ReceivedAttachmentFetchPurpose::Manual,
            metadata,
        )
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    serde_json::to_value(response).map_err(|error| error.to_string())
}

/// Test-only: rewrites an app room's stored instance so its claimed bundle
/// hash no longer names the bundle bytes the pin serves, as a tampered
/// message would. The open must refuse it with `webxdc_bundle_mismatch`.
pub async fn webxdc_tamper_room_bundle(
    state: &DesktopState,
    space: &str,
    channel: &str,
) -> Result<Value, String> {
    let view = state
        .webxdc_app_room(space, channel)
        .await
        .map_err(|error| {
            crate::command_error::CommandError::from(error)
                .code()
                .to_owned()
        })?;
    let mut record = view
        .instance
        .ok_or_else(|| "webxdc_instance_missing".to_owned())?;
    let original = record.bundle_hash;
    record.bundle_hash = if original == [0xAB; 32] {
        [0xAC; 32]
    } else {
        [0xAB; 32]
    };
    let key = state.webxdc_device_key().await.map_err(webxdc_error)?;
    state
        .app()
        .store()
        .webxdc_state()
        .put_app_room_instance(&key, &record)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "tampered": true,
        "instance": record.instance_hex(),
        "originalBundleHash": hex(&original),
        "claimedBundleHash": hex(&record.bundle_hash),
    }))
}

/// The evaluator's view of one join link (mirror role and admission).
pub fn join_link_state(
    state: &DesktopState,
    space: &str,
    link_operation_id: &str,
) -> Result<Value, String> {
    crate::state::swarm_coverage::join_link_state(
        state,
        space,
        link_operation_id,
        hub_core::time::unix_now_ms_saturating(),
    )
}

/// The intensive run: a Space's newest effective governance checkpoint here
/// and the state root this device recomputed for it.
pub fn space_checkpoint(state: &DesktopState, space: &str) -> Result<Value, String> {
    crate::state::swarm_coverage::space_checkpoint(state, space)
}

/// Harness only: a bot whose keys are sealed with an app password
/// (`HUB_SWARM_DATA_KEY_PASSWORD`) types it at start, as a person does at the
/// lock screen after a restart; `true` when it was locked and is now open.
pub async fn unlock_with_password(state: &DesktopState, password: String) -> Result<bool, String> {
    let status = state
        .app_lock_status()
        .map_err(|error| format!("{error:?}"))?;
    let status = serde_json::to_value(status).map_err(|error| error.to_string())?;
    if status["locked"] != true {
        return Ok(false);
    }
    state
        .app_unlock(password)
        .await
        .map(|_| true)
        .map_err(|error| format!("{error:?}"))
}

/// Harness only: wake the backup buddy runtime now.
pub fn backup_wake(state: &DesktopState) {
    state.app().wake_backup_buddies();
}

/// Harness only: how many far-future backup grants this process refused.
pub fn backup_trust_refusals() -> u64 {
    hub_app::backup_trust_refusals()
}

/// Harness only: clear the far-future grant refusal count.
pub fn reset_backup_trust_refusals() {
    hub_app::reset_backup_trust_refusals();
}

/// Removes one downloaded file's local custody as the Downloads window does.
pub async fn remove_download(
    state: &DesktopState,
    target: Value,
    expected: Value,
) -> Result<Value, String> {
    crate::state::swarm_coverage::remove_download(state, target, expected).await
}

/// The standing trust statements this device holds with `peer`, with their
/// sequence and grant/revoke bit.
pub fn backup_trust_standing(state: &DesktopState, peer: &str) -> Result<Value, String> {
    let peer = crate::state::parse_account_id(peer).map_err(|_| "invalid_account_id")?;
    let local = account_id(state)?;
    let standing = state
        .app()
        .store()
        .backup_buddies()
        .trust(local, peer)
        .map_err(|error| error.to_string())?;
    let row = |statement: Option<hub_core::account_backup_buddy::SignedBackupTrust>| {
        statement.map_or(Value::Null, |statement| {
            json!({
                "sequence": statement.unsigned.sequence,
                "granted": statement.unsigned.granted,
            })
        })
    };
    Ok(json!({"own": row(standing.own), "peer": row(standing.peer)}))
}

/// The latest signed backup trust statement this account made about `peer`.
pub fn backup_trust_statement(state: &DesktopState, peer: &str) -> Result<Value, String> {
    let peer = crate::state::parse_account_id(peer).map_err(|_| "invalid_account_id")?;
    let local = account_id(state)?;
    let standing = state
        .app()
        .store()
        .backup_buddies()
        .trust(local, peer)
        .map_err(|error| error.to_string())?;
    let statement = standing
        .own
        .ok_or_else(|| "backup_trust_missing".to_owned())?;
    let bytes =
        hub_core::codec::encode_canonical_body(&statement).map_err(|error| error.to_string())?;
    Ok(json!({
        "statement": hex(&bytes),
        "sequence": statement.unsigned.sequence,
        "granted": statement.unsigned.granted,
    }))
}

/// Replays a signed backup trust statement into this device's store, as the
/// backup meeting would after it arrives again. Answers the store's outcome.
pub fn backup_trust_replay(
    state: &DesktopState,
    statement: &str,
    received_at_ms: u64,
) -> Result<Value, String> {
    let bytes = data_encoding::HEXLOWER
        .decode(statement.as_bytes())
        .map_err(|error| error.to_string())?;
    let statement: hub_core::account_backup_buddy::SignedBackupTrust =
        hub_core::codec::decode_canonical_body(&bytes).map_err(|error| error.to_string())?;
    let local = account_id(state)?;
    let outcome = state
        .app()
        .store()
        .backup_buddies()
        .record_trust_at(local, &statement, received_at_ms)
        .map_err(|error| error.to_string())?;
    Ok(json!({ "outcome": format!("{outcome:?}") }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_bundles_are_valid_and_the_min_api_one_asks_for_a_newer_host() {
        let plain = webxdc_probe_bundle("plain").unwrap();
        assert_eq!(crate::webxdc::probe_verify_bundle(&plain), Ok(()));
        let upgraded = webxdc_probe_bundle("plain_v2").unwrap();
        assert_ne!(
            hub_core::webxdc::app_bundle_hash(&plain),
            hub_core::webxdc::app_bundle_hash(&upgraded)
        );
        let newer = webxdc_probe_bundle("min_api_2").unwrap();
        assert_eq!(
            crate::webxdc::probe_verify_bundle(&newer),
            Err("webxdc_needs_newer_app")
        );
    }
}

/// Headless builds have no webxdc runtime: the probe is refused.
#[cfg(not(feature = "gui"))]
pub async fn webxdc_set_room_app_bundle(
    _state: &DesktopState,
    _space: &str,
    _channel: &str,
    _kind: &str,
    _reset: bool,
) -> Result<Value, String> {
    Err("webxdc probes need the GUI build".to_owned())
}

/// Headless builds have no webxdc runtime: the probe is refused.
#[cfg(not(feature = "gui"))]
pub async fn webxdc_send_dm_app(
    _state: &DesktopState,
    _peer: &str,
    _bundle: Vec<u8>,
) -> Result<Value, String> {
    Err("webxdc probes need the GUI build".to_owned())
}

/// Headless builds have no webxdc runtime: the probe is refused.
#[cfg(not(feature = "gui"))]
pub async fn webxdc_open_probe(_state: &DesktopState, _args: &Value) -> Result<Value, String> {
    Err("webxdc probes need the GUI build".to_owned())
}
