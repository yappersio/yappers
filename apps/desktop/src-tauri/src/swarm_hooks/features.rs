//! Test-only adapters for the coverage probes of features that landed after the 0.0.2 round
//! (ranks 78 and on): the binding the Storage commands carry, the link preview service probe,
//! My Yapps, sticker pack files, links and the sticker catalog, and the Space avatar's blob.
//! Each one is what the matching Tauri command (or the renderer's flow around it) does, without
//! the window. Every function here is reached only through `--coverage` on a swarm build.

use serde_json::{Value, json};

use super::DesktopState;

fn code(error: crate::command_error::CommandError) -> String {
    error.code().to_owned()
}

/// The `LocalDeviceBinding` the Storage and cache commands carry, as JSON.
pub async fn local_binding(state: &DesktopState) -> Result<Value, String> {
    let binding = crate::state::swarm_coverage::local_binding(state).await?;
    serde_json::to_value(binding).map_err(|error| error.to_string())
}

/// Rank 78: the preview fetches this process made, and what each preview host answers for
/// `url` when asked directly.
pub async fn link_preview_probe(
    state: &DesktopState,
    url: Option<String>,
) -> Result<Value, String> {
    crate::state::swarm_coverage::link_preview_probe(state, url).await
}

#[cfg(feature = "gui")]
/// "Save to My Yapps" on the Yapp instance `instance` (`my_yapps_save_instance`).
pub async fn my_yapps_save_instance(state: &DesktopState, instance: &str) -> Result<Value, String> {
    let request = serde_json::from_value(json!({ "instance": instance }))
        .map_err(|error| error.to_string())?;
    let kept = crate::my_yapps::save_instance(state, request)
        .await
        .map_err(code)?;
    serde_json::to_value(kept).map_err(|error| error.to_string())
}

#[cfg(feature = "gui")]
/// The official and kept Yapps (`my_yapps_list`).
pub fn my_yapps_list(state: &DesktopState) -> Result<Value, String> {
    serde_json::to_value(crate::my_yapps::list(state)).map_err(|error| error.to_string())
}

#[cfg(feature = "gui")]
/// A kept Yapp's bundle bytes (`my_yapps_bundle`), as a chat's send reads them.
pub fn my_yapps_bundle(state: &DesktopState, id: &str) -> Result<Vec<u8>, String> {
    let request = serde_json::from_value(json!({ "id": id })).map_err(|error| error.to_string())?;
    let bundle = crate::my_yapps::bundle(state, request).map_err(code)?;
    let bundle = serde_json::to_value(bundle).map_err(|error| error.to_string())?;
    serde_json::from_value(bundle["bytes"].clone()).map_err(|error| error.to_string())
}

#[cfg(feature = "gui")]
/// The sticker catalog, fetched and verified after the privacy notice was answered
/// (`sticker_catalog_fetch` with `acknowledgeIp`).
pub async fn sticker_catalog_fetch(state: &DesktopState) -> Result<Value, String> {
    let request = serde_json::from_value(json!({ "acknowledgeIp": true }))
        .map_err(|error| error.to_string())?;
    let catalog = crate::sticker_catalog::fetch_catalog(state, request)
        .await
        .map_err(code)?;
    serde_json::to_value(catalog).map_err(|error| error.to_string())
}

#[cfg(feature = "gui")]
/// One catalog pack downloaded, verified and installed (`sticker_catalog_install`).
pub async fn sticker_catalog_install(state: &DesktopState, pack_id: &str) -> Result<Value, String> {
    let installed = crate::sticker_catalog::install_pack(state, pack_id.to_owned())
        .await
        .map_err(code)?;
    serde_json::to_value(installed).map_err(|error| error.to_string())
}

/// Stores every sticker of a pack read through `read` as the import dialog's Add does: each
/// image converted by the host, then stored as a personal sticker. Answers the manifest's id and
/// the stored sticker ids, in the manifest's order.
async fn add_pack<F, Fut>(
    state: &DesktopState,
    manifest: &crate::sticker_pack_link::PackLinkManifest,
    read: F,
) -> Result<Value, String>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<
            Output = Result<hub_app::ImportedSticker, crate::sticker_pack_link::PackLinkError>,
        >,
{
    let mut stored = Vec::new();
    for entry in &manifest.stickers {
        let sticker = read(entry.file.clone())
            .await
            .map_err(|error| error.code().to_owned())?;
        let kept = state
            .expressions_store_sticker(&sticker.bytes)
            .map_err(|error| code(crate::command_error::CommandError::from(error)))?;
        let kept = serde_json::to_value(kept).map_err(|error| error.to_string())?;
        stored.push(json!({ "stickerId": kept["stickerId"], "title": entry.title }));
    }
    Ok(json!({ "packId": manifest.id, "stickers": stored }))
}

/// Imports the pack a link names (`sticker_pack_link_preview`, then `sticker_pack_link_sticker`
/// for each sticker, then the renderer's store).
pub async fn sticker_pack_link_import(state: &DesktopState, link: &str) -> Result<Value, String> {
    let source = crate::sticker_pack_link::HttpsPackSource::new()
        .map_err(|error| error.code().to_owned())?;
    let (_, manifest) = crate::sticker_pack_link::fetch_manifest(&source, link)
        .await
        .map_err(|error| error.code().to_owned())?;
    let source = &source;
    add_pack(state, &manifest, |file| async move {
        crate::sticker_pack_link::fetch_sticker(source, link, &file).await
    })
    .await
}

/// A two-sticker `.pack` zip the website's pack maker writes: one folder with `pack.json` and
/// the two images `one` and `two` (PNGs the probe made).
fn pack_zip(seed: u64, one: Vec<u8>, two: Vec<u8>) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let manifest = json!({
        "version": 1,
        "id": format!("swarm-file-{:x}", seed & 0xffff_ffff),
        "title": { "en": "Swarm file pack" },
        "author": "Yappers swarm",
        "license": "CC0-1.0",
        "cover": "one.png",
        "stickers": [
            { "file": "one.png", "title": "One", "emoji": ["🙂"] },
            { "file": "two.png", "title": "Two", "emoji": ["🎉"] },
        ],
    });
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in [
        ("swarm-pack/pack.json", manifest.to_string().into_bytes()),
        ("swarm-pack/one.png", one),
        ("swarm-pack/two.png", two),
    ] {
        writer
            .start_file(name, options)
            .map_err(|error| error.to_string())?;
        writer
            .write_all(&bytes)
            .map_err(|error| error.to_string())?;
    }
    Ok(writer
        .finish()
        .map_err(|error| error.to_string())?
        .into_inner())
}

/// Imports a generated `.pack` file (`sticker_pack_file_open`, `sticker_pack_file_sticker` for
/// each sticker, the renderer's store, `sticker_pack_file_close`).
pub async fn sticker_pack_file_import(
    state: &DesktopState,
    seed: u64,
    one: Vec<u8>,
    two: Vec<u8>,
) -> Result<Value, String> {
    let archive = pack_zip(seed, one, two)?;
    let (token, manifest) = crate::sticker_pack_file::open_pack(archive)
        .await
        .map_err(|error| error.code().to_owned())?;
    let token_ref = &token;
    let result = add_pack(state, &manifest, |file| async move {
        crate::sticker_pack_file::pack_sticker(token_ref, &file).await
    })
    .await;
    crate::sticker_pack_file::close_pack(&token);
    result
}

/// The ciphertext blob of the Space's current avatar on this device, and whether this device's
/// blob store holds it.
pub fn space_avatar_blob(state: &DesktopState, space_id: &str) -> Result<Value, String> {
    let room = crate::state::swarm_coverage::parse_room(space_id)?;
    let blob = hub_app::swarm_hooks::space_avatar_blob(state.app(), room)?;
    let held = match &blob {
        Some(hash) => hub_app::swarm_hooks::blob_held(state.app(), hash)?,
        None => false,
    };
    Ok(json!({ "blob": blob, "held": held }))
}

/// Whether this device's blob store still holds the ciphertext blob `hash`.
pub fn blob_held(state: &DesktopState, hash: &str) -> Result<bool, String> {
    hub_app::swarm_hooks::blob_held(state.app(), hash)
}

/// The headless bot (no `gui`) has no My Yapps or sticker catalog: they live in GUI-only
/// modules. A probe that needs them reports `unavailable_headless`.
#[cfg(not(feature = "gui"))]
mod headless {
    use super::{DesktopState, Value};

    const HEADLESS: &str = "unavailable_headless";

    pub async fn my_yapps_save_instance(_: &DesktopState, _: &str) -> Result<Value, String> {
        Err(HEADLESS.to_owned())
    }

    pub fn my_yapps_list(_: &DesktopState) -> Result<Value, String> {
        Err(HEADLESS.to_owned())
    }

    pub fn my_yapps_bundle(_: &DesktopState, _: &str) -> Result<Vec<u8>, String> {
        Err(HEADLESS.to_owned())
    }

    pub async fn sticker_catalog_fetch(_: &DesktopState) -> Result<Value, String> {
        Err(HEADLESS.to_owned())
    }

    pub async fn sticker_catalog_install(_: &DesktopState, _: &str) -> Result<Value, String> {
        Err(HEADLESS.to_owned())
    }
}
#[cfg(not(feature = "gui"))]
pub use headless::*;
