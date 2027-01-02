//! The `.xdc` handler (note 33, S2): an in-memory zip with its guards, plus the
//! sandbox headers, the prelude and the host's `webxdc.js`. Nothing is ever
//! unpacked to disk, and a request can only name one exact normalized entry.

use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
    path::Path,
};

use serde::Serialize;
use tauri::http::{Method, Request, Response, StatusCode, Uri, header};
use zip::ZipArchive;

use crate::webxdc::{hints, js};
pub(crate) use crate::yapp_notify::YappPermission;

/// Note 33 section 2.1: 10 MB compressed, 30 MB unpacked, 500 entries.
pub(crate) const MAX_ENTRIES: usize = 500;
pub(crate) const MAX_ARCHIVE_BYTES: usize = 10 * 1024 * 1024;
pub(crate) const MAX_ENTRY_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_TOTAL_BYTES: u64 = 30 * 1024 * 1024;
pub(crate) const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_NAME_BYTES: usize = 200;
const MAX_NAME_CHARS: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_DESCRIPTION_BYTES: usize = 2_000;
const MAX_AUTHOR_CHARS: usize = 80;
const MAX_AUTHOR_BYTES: usize = 240;
const MAX_HOMEPAGE_BYTES: usize = 2_048;
const MAX_ICON_PATH_BYTES: usize = 256;
const MAX_MANIFEST_LANGUAGES: usize = 16;
/// The host's theme kit (`theme.rs`), served like `webxdc.js`: the host's file wins over an
/// archive entry of the same name.
pub(crate) const THEME_FILE: &str = "yappers-theme.css";
/// The host's base layer every Yapp gets unless it opts out (`theme.rs`); same serving rule.
pub(crate) const BASE_FILE: &str = "yappers-base.css";
/// The `@font-face` rules of the app's bundled fonts, for a themed Yapp (`theme.rs`).
pub(crate) const FONTS_FILE: &str = "yappers-fonts.css";
/// The fixed `[yappers] categories` list; anything else is ignored.
const MANIFEST_CATEGORIES: &[&str] = &["games", "productivity", "social", "tools", "fun"];
/// The most `[yappers] permissions` entries read; the rest are ignored.
///
/// bound: object -- the shape of one manifest; nothing accumulates.
const MAX_MANIFEST_PERMISSIONS: usize = 32;

/// The scheme wry serves the desktop view from; Tauri never registers it. The
/// mobile views serve the same origin natively.
#[cfg(desktop)]
pub(crate) const SCHEME: &str = "xdc";

/// The handler is addressed as `xdc://localhost` on macOS/Linux and as
/// `http://xdc.localhost` on Windows. The response CSP names both so one
/// document works on every engine the runner may later support.
const XDC_ORIGINS: &str = "xdc://localhost http://xdc.localhost";

const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), \
display-capture=(), clipboard-read=(), usb=(), serial=(), hid=(), payment=(), \
accelerometer=(), gyroscope=(), magnetometer=()";

/// One verified mini app: entry names are normalized and every entry is read
/// into memory before anything is served.
#[derive(Debug)]
pub(crate) struct XdcArchive {
    entries: BTreeMap<String, Vec<u8>>,
    manifest: Option<MiniAppManifest>,
    initial: js::InitialData,
}

impl XdcArchive {
    /// Parse and verify a `.xdc` zip. The directory is checked completely before
    /// any entry is inflated. A manifest that requires a newer host refuses the
    /// archive before a view exists.
    pub(crate) fn load(bytes: &[u8], mut initial: js::InitialData) -> Result<Self, XdcError> {
        let entries = parse_entries(bytes)?;
        let manifest = parse_manifest(&entries);
        if manifest
            .as_ref()
            .is_some_and(|manifest| manifest.needs_newer_app)
        {
            return Err(XdcError::NeedsNewerApp);
        }
        initial.link_video = manifest.as_ref().is_some_and(|m| m.metadata.link_video);
        Ok(Self {
            entries,
            manifest,
            initial,
        })
    }

    pub(crate) fn link_video(&self) -> bool {
        self.initial.link_video
    }

    /// The manifest line the host chrome shows, read as plain clipped text.
    pub(crate) fn manifest_name(&self) -> Option<String> {
        self.manifest
            .as_ref()
            .and_then(|manifest| manifest.name.clone())
    }

    /// The known permissions the manifest asks for.
    pub(crate) fn permissions(&self) -> &[YappPermission] {
        self.manifest
            .as_ref()
            .map_or(&[][..], |manifest| manifest.metadata.permissions.as_slice())
    }

    /// How the manifest takes the Yappers theme: the base layer unless it opts out.
    pub(crate) fn theme_mode(&self) -> ThemeMode {
        self.manifest
            .as_ref()
            .map_or(ThemeMode::Base, |manifest| manifest.metadata.theme)
    }

    /// Whether the host injects the look (variables, colour scheme, base layer): every Yapp
    /// except one that says `[yappers] theme = "none"`.
    pub(crate) fn wants_theme(&self) -> bool {
        self.theme_mode() != ThemeMode::None
    }

    /// The app's look a themed page starts with.
    pub(crate) fn set_theme(&mut self, theme: Option<super::theme::YappTheme>) {
        self.initial.theme = theme;
    }

    /// What the page learns about `webxdc.notifications` before its first line runs.
    pub(crate) fn set_notifications(
        &mut self,
        notifications: Option<crate::yapp_notify::PermissionState>,
    ) {
        self.initial.notifications = notifications;
    }

    /// The engine self-test's one-page archive. It carries an empty initial
    /// state, so the prelude it gets is the one every app gets.
    pub(crate) fn self_test(page: &str) -> Self {
        Self {
            entries: BTreeMap::from([("index.html".to_owned(), page.as_bytes().to_vec())]),
            manifest: None,
            initial: js::InitialData::new(
                String::new(),
                String::new(),
                "dm".to_owned(),
                false,
                BTreeMap::new(),
            ),
        }
    }

    /// The prelude a phone injects into every frame: the whole one but for the storage map, so it
    /// stays small whatever the app keeps. The pages themselves are served with the map
    /// ([`serve`]), before any script of theirs.
    #[cfg(any(mobile, test))]
    pub(crate) fn injected_prelude(&self) -> String {
        js::prelude(&self.initial.without_storage())
    }

    /// The prelude this instance carries, for the view's initialization
    /// scripts in every frame.
    #[cfg_attr(mobile, allow(dead_code))]
    pub(crate) fn prelude(&self) -> String {
        js::prelude(&self.initial)
    }

    /// The data a test's view starts with.
    #[cfg(test)]
    pub(crate) fn set_local(&mut self, local: BTreeMap<String, String>) {
        self.initial.local = local;
    }

    /// The manifest name, the icon hash and the self-description of a bundle
    /// the host is about to send or show: the sender claims the name and icon
    /// in the instance message, and the receiver verifies the bytes when it
    /// opens the bundle. The trust card reads `metadata` from the bundle.
    pub(crate) fn summary(bytes: &[u8]) -> Result<XdcSummary, XdcError> {
        let entries = parse_entries(bytes)?;
        let manifest = parse_manifest(&entries);
        let icon_name = manifest
            .as_ref()
            .and_then(|manifest| manifest.metadata.icon.as_deref())
            .or_else(|| root_icon(&entries));
        Ok(XdcSummary {
            manifest_name: manifest.as_ref().and_then(|manifest| manifest.name.clone()),
            icon_hash: icon_name
                .and_then(|name| entries.get(name))
                .map(|icon| *blake3::hash(icon).as_bytes()),
            metadata: manifest
                .as_ref()
                .map(|manifest| manifest.metadata.clone())
                .unwrap_or_default(),
            bundle_hash: hub_core::webxdc::app_bundle_hash(bytes),
            setup: manifest.map_or(Ok(Vec::new()), |manifest| manifest.setup),
        })
    }
}

impl XdcArchive {
    /// The picture [`XdcArchive::summary`] hashes as the icon: the manifest's declared `icon`
    /// entry or a root `icon.png` / `icon.jpg`. `None` when there is none, when it is not a
    /// raster or SVG image by its name, or when it is over [`MAX_ICON_BYTES`]; the caller shows
    /// its generic mark then. Read as an image only, never served from the sealed origin.
    pub(crate) fn icon(bytes: &[u8]) -> Result<Option<YappIcon>, XdcError> {
        let entries = parse_entries(bytes)?;
        let manifest = parse_manifest(&entries);
        let name = manifest
            .as_ref()
            .and_then(|manifest| manifest.metadata.icon.as_deref())
            .or_else(|| root_icon(&entries));
        let Some((name, data)) = name.and_then(|name| Some((name, entries.get(name)?))) else {
            return Ok(None);
        };
        let mime = content_type(name);
        if !ICON_MIME_TYPES.contains(&mime) || data.len() > MAX_ICON_BYTES {
            return Ok(None);
        }
        Ok(Some(YappIcon {
            mime,
            hash: *blake3::hash(data).as_bytes(),
            bytes: data.clone(),
        }))
    }
}

/// The icons a bundle may show: raster images and SVG (shown only as an `<img>`).
const ICON_MIME_TYPES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/svg+xml",
];

/// A bundle's icon picture is shown in lists, so it stays small.
pub(crate) const MAX_ICON_BYTES: usize = 256 * 1024;

/// One bundle's icon picture, as [`XdcArchive::icon`] found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct YappIcon {
    pub(crate) mime: &'static str,
    /// BLAKE3 of `bytes`: the `icon_hash` the sender's instance message carries.
    pub(crate) hash: [u8; 32],
    pub(crate) bytes: Vec<u8>,
}

/// The manifest summary a sender puts in the instance message, plus the
/// self-description the trust card shows.
#[derive(Clone, Debug)]
pub(crate) struct XdcSummary {
    pub(crate) manifest_name: Option<String>,
    pub(crate) icon_hash: Option<[u8; 32]>,
    pub(crate) metadata: ManifestMetadata,
    /// BLAKE3 of the plaintext bundle: the same hash an app room pin names.
    pub(crate) bundle_hash: [u8; 32],
    /// `[[yappers.setup]]` (ADR 0069), or `Err` when the declaration cannot be read whole: such a
    /// Yapp needs a newer version and is never sent.
    pub(crate) setup: Result<Vec<super::setup::SetupField>, super::setup::InvalidSetupDeclaration>,
}

/// What a Yapp says about itself in `[yappers]`. Every value is hostile text:
/// bounded, stripped of control and bidirectional formatting characters, and
/// never treated as markup or a path the host did not find in the archive.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestMetadata {
    pub(crate) description: Option<String>,
    pub(crate) author: Option<String>,
    /// Only an `https` URL with no credentials, whole (a cut URL would be another address).
    pub(crate) homepage: Option<String>,
    pub(crate) categories: Vec<String>,
    /// `[yappers] storage_quota` in compressed bytes. The host applies
    /// `min(declared, host maximum)`; a raise asks the person on open.
    pub(crate) storage_quota_bytes: Option<u64>,
    /// The bundle entry of the icon: the declared path when it exists, else
    /// the root `icon.png` or `icon.jpg`. It feeds the icon hash; the trust card
    /// does not receive it.
    #[serde(skip)]
    pub(crate) icon: Option<String>,
    pub(crate) l10n: BTreeMap<String, ManifestLocalized>,
    /// The `[yappers] permissions` this host knows, in the order the manifest names them, each
    /// once. An id this host does not know is dropped here and shown nowhere.
    pub(crate) permissions: Vec<YappPermission>,
    /// Only a literal true opts into the host's constrained video player.
    pub(crate) link_video: bool,
    /// `[yappers] theme`: `"app"` the full kit, `"none"` nothing, anything else the base layer.
    #[serde(skip)]
    pub(crate) theme: ThemeMode,
}

/// How a Yapp takes the Yappers theme (`theme.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    /// The default: the `--yp-*` variables, the colour scheme and the lowest-priority base layer
    /// (`yappers-base.css`); every rule the Yapp writes wins.
    #[default]
    Base,
    /// `theme = "app"`: the variables and the full kit with its `yp-*` classes.
    App,
    /// `theme = "none"`: nothing is injected.
    None,
}

/// One `[yappers.l10n.<lang>]` table; either field may be absent, in which case
/// the reader falls back to the base `name` or `description`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestLocalized {
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
}

/// What `manifest.toml` claims. Unknown keys anywhere are ignored; the fields
/// that can bind an older host are checked fail-closed.
#[derive(Debug, Clone)]
struct MiniAppManifest {
    name: Option<String>,
    metadata: ManifestMetadata,
    needs_newer_app: bool,
    setup: Result<Vec<super::setup::SetupField>, super::setup::InvalidSetupDeclaration>,
}

/// Parse `manifest.toml` with the workspace TOML reader. An absent, oversized
/// or syntactically broken manifest is a standard app with no claims: the file
/// name stands in. A valid file whose `[yappers]` fields have the wrong type or
/// value asks for a newer host instead of being ignored. `version`,
/// `update_url`, `auto_update` and `author_key` are reserved: the TOML reader
/// parses them and this host deliberately ignores them until updates land.
fn parse_manifest(entries: &BTreeMap<String, Vec<u8>>) -> Option<MiniAppManifest> {
    let bytes = entries.get("manifest.toml")?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let value: toml::Value = toml::from_str(text).ok()?;
    let table = value.as_table()?;
    let name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .and_then(plain_manifest_name);
    let yappers = table.get("yappers").and_then(toml::Value::as_table);
    let metadata = yappers.map_or_else(
        || ManifestMetadata {
            icon: root_icon(entries).map(str::to_owned),
            ..ManifestMetadata::default()
        },
        |yappers| manifest_metadata(yappers, entries),
    );
    let setup = super::setup::parse_setup(yappers.and_then(|yappers| yappers.get("setup")));
    let needs_newer_app =
        table.get("yappers").is_some_and(yappers_needs_newer_app) || setup.is_err();
    Some(MiniAppManifest {
        name,
        metadata,
        needs_newer_app,
        setup,
    })
}

fn manifest_metadata(table: &toml::Table, entries: &BTreeMap<String, Vec<u8>>) -> ManifestMetadata {
    let mut metadata = ManifestMetadata {
        description: table
            .get("description")
            .and_then(toml::Value::as_str)
            .and_then(|text| {
                bounded_manifest_text(text, MAX_DESCRIPTION_CHARS, MAX_DESCRIPTION_BYTES)
            }),
        author: table
            .get("author")
            .and_then(toml::Value::as_str)
            .and_then(|text| bounded_manifest_text(text, MAX_AUTHOR_CHARS, MAX_AUTHOR_BYTES)),
        homepage: table
            .get("homepage")
            .and_then(toml::Value::as_str)
            .and_then(https_homepage),
        categories: manifest_categories(table.get("categories")),
        storage_quota_bytes: manifest_storage_quota(table.get("storage_quota")),
        icon: None,
        l10n: BTreeMap::new(),
        permissions: manifest_permissions(table.get("permissions")),
        link_video: table.get("link_video").and_then(toml::Value::as_bool) == Some(true),
        theme: match table.get("theme").and_then(toml::Value::as_str) {
            Some("app") => ThemeMode::App,
            Some("none") => ThemeMode::None,
            _ => ThemeMode::Base,
        },
    };
    metadata.icon = table
        .get("icon")
        .and_then(toml::Value::as_str)
        .and_then(safe_bundle_path)
        .filter(|path| entries.contains_key(*path))
        .map(str::to_owned)
        .or_else(|| root_icon(entries).map(str::to_owned));
    if let Some(l10n) = table.get("l10n").and_then(toml::Value::as_table) {
        for (language, value) in l10n {
            if metadata.l10n.len() >= MAX_MANIFEST_LANGUAGES {
                break;
            }
            if !manifest_language(language) {
                continue;
            }
            let Some(fields) = value.as_table() else {
                continue;
            };
            let name = fields
                .get("name")
                .and_then(toml::Value::as_str)
                .and_then(|text| bounded_manifest_text(text, MAX_NAME_CHARS, MAX_NAME_BYTES));
            let description = fields
                .get("description")
                .and_then(toml::Value::as_str)
                .and_then(|text| {
                    bounded_manifest_text(text, MAX_DESCRIPTION_CHARS, MAX_DESCRIPTION_BYTES)
                });
            if name.is_some() || description.is_some() {
                metadata
                    .l10n
                    .insert(language.clone(), ManifestLocalized { name, description });
            }
        }
    }
    metadata
}

fn manifest_categories(value: Option<&toml::Value>) -> Vec<String> {
    let Some(values) = value.and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    let mut categories = Vec::new();
    for category in values.iter().filter_map(toml::Value::as_str) {
        let category = category.trim().to_ascii_lowercase();
        if MANIFEST_CATEGORIES.contains(&category.as_str()) && !categories.contains(&category) {
            categories.push(category);
        }
    }
    categories
}

/// `[yappers] storage_quota` in compressed bytes. Only a positive integer up
/// to the per-author-device update share is a declaration; anything else is none,
/// never a reason to refuse the Yapp.
fn manifest_storage_quota(value: Option<&toml::Value>) -> Option<u64> {
    value
        .and_then(toml::Value::as_integer)
        .and_then(|bytes| u64::try_from(bytes).ok())
        .filter(|bytes| {
            (1..=hub_core::webxdc::WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE).contains(bytes)
        })
}

/// `[yappers] permissions = ["notifications", ...]`: the known ids, each once. Anything else (an
/// unknown id, a non-string, a list that is not a list) is ignored: permissions only ever add.
fn manifest_permissions(value: Option<&toml::Value>) -> Vec<YappPermission> {
    let Some(values) = value.and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    let mut permissions = Vec::new();
    for id in values
        .iter()
        .take(MAX_MANIFEST_PERMISSIONS)
        .filter_map(toml::Value::as_str)
    {
        if let Some(permission) = YappPermission::from_id(id.trim())
            && !permissions.contains(&permission)
        {
            permissions.push(permission);
        }
    }
    permissions
}

/// A declared icon path is a plain relative bundle path: no root, no `..`, no
/// backslashes and no control characters.
fn safe_bundle_path(value: &str) -> Option<&str> {
    if value.is_empty()
        || value.len() > MAX_ICON_PATH_BYTES
        || value.starts_with('/')
        || value.contains('\\')
        || value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value)
}

/// A homepage the trust card may show: `https`, a host, no credentials, within its bound and
/// free of control characters. Anything else (`javascript:`, `file:`, a cut URL) is dropped.
fn https_homepage(text: &str) -> Option<String> {
    if text.len() > MAX_HOMEPAGE_BYTES || text.chars().any(char::is_control) {
        return None;
    }
    let url = reqwest::Url::parse(text).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn root_icon(entries: &BTreeMap<String, Vec<u8>>) -> Option<&'static str> {
    ["icon.png", "icon.jpg"]
        .into_iter()
        .find(|name| entries.contains_key(*name))
}

fn bounded_manifest_text(value: &str, max_chars: usize, max_bytes: usize) -> Option<String> {
    let mut out = String::new();
    for (index, character) in value
        .chars()
        .filter(|character| crate::yapp_notify::shown_in_a_name(*character))
        .enumerate()
    {
        if index >= max_chars || out.len() + character.len_utf8() > max_bytes {
            break;
        }
        out.push(character);
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

pub(super) fn manifest_language(value: &str) -> bool {
    let bytes = value.as_bytes();
    (2..=35).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

/// The design's `[yappers]` gate: a higher `min_api`, any capability list (this
/// host knows none), or a v1 schema number above 1 refuses. A present field
/// with the wrong type or an out-of-range value also refuses.
fn yappers_needs_newer_app(value: &toml::Value) -> bool {
    let Some(table) = value.as_table() else {
        return true;
    };
    if table.get("min_api").is_some_and(api_needs_newer)
        || table.get("api").is_some_and(api_needs_newer)
    {
        return true;
    }
    if let Some(value) = table.get("manifest")
        && value.as_integer() != Some(1)
    {
        return true;
    }
    if let Some(value) = table.get("required") {
        let Some(ids) = value.as_array() else {
            return true;
        };
        if !ids.is_empty() {
            return true;
        }
    }
    false
}

fn api_needs_newer(value: &toml::Value) -> bool {
    value.as_integer().is_none_or(|api| {
        !(1..=i64::from(u16::MAX)).contains(&api)
            || api > i64::from(hub_core::webxdc::MINIAPP_HOST_API)
    })
}

fn plain_manifest_name(name: String) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|character| crate::yapp_notify::shown_in_a_name(*character))
        .take(MAX_NAME_CHARS)
        .collect();
    (!name.trim().is_empty()).then_some(name)
}

const EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const EOCD64_LOCATOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const EOCD64_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const EOCD_BYTES: usize = 22;
const EOCD64_LOCATOR_BYTES: usize = 20;
const EOCD64_BYTES: usize = 56;

fn read_u16(bytes: &[u8], at: usize) -> u64 {
    bytes
        .get(at..at + 2)
        .map_or(0, |b| u64::from(u16::from_le_bytes([b[0], b[1]])))
}

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    bytes
        .get(at..at + 8)
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .map_or(0, u64::from_le_bytes)
}

/// The largest entry count any end-of-central-directory record of `bytes` claims, read
/// before the reader walks the directory (hostile audit YI-4). Every candidate the reader may
/// pick counts: each end record in the trailing comment window, and for one preceded by a
/// ZIP64 locator, each ZIP64 end record between the offset a locator names and the last
/// locator, as the reader searches them. One pass over the window and at most one pass over the
/// archive, which is already bounded; an unrelated record only refuses a hostile archive.
fn claimed_entries(bytes: &[u8]) -> u64 {
    let Some(last) = bytes.len().checked_sub(EOCD_BYTES) else {
        return 0;
    };
    let window_start = bytes
        .len()
        .saturating_sub(EOCD_BYTES + usize::from(u16::MAX));
    let mut claimed = 0_u64;
    let mut zip64_range: Option<(usize, usize)> = None;
    for eocd in window_start..=last {
        if bytes[eocd..eocd + 4] != EOCD_SIGNATURE {
            continue;
        }
        claimed = claimed
            .max(read_u16(bytes, eocd + 8))
            .max(read_u16(bytes, eocd + 10));
        let Some(locator) = eocd.checked_sub(EOCD64_LOCATOR_BYTES) else {
            continue;
        };
        if bytes[locator..locator + 4] != EOCD64_LOCATOR_SIGNATURE {
            continue;
        }
        let named = usize::try_from(read_u64(bytes, locator + 8))
            .unwrap_or(usize::MAX)
            .min(locator);
        zip64_range = Some(zip64_range.map_or((named, locator), |(start, end)| {
            (start.min(named), end.max(locator))
        }));
    }
    if let Some((start, end)) = zip64_range {
        for record in start..end {
            if record + EOCD64_BYTES <= bytes.len() && bytes[record..record + 4] == EOCD64_SIGNATURE
            {
                claimed = claimed
                    .max(read_u64(bytes, record + 24))
                    .max(read_u64(bytes, record + 32));
            }
        }
    }
    claimed
}

/// Verify and read every entry of a bundle, checking the directory completely
/// before any entry is inflated.
fn parse_entries(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, XdcError> {
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(XdcError::ArchiveTooLarge);
    }
    // Hostile audit YI-4: the reader builds a record per directory entry before its count can
    // be checked, so the count the end records claim is checked first.
    if claimed_entries(bytes) > MAX_ENTRIES as u64 {
        return Err(XdcError::TooManyEntries);
    }
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|error| XdcError::Zip(error.to_string()))?;
    if archive.len() > MAX_ENTRIES {
        return Err(XdcError::TooManyEntries);
    }
    let mut entries = BTreeMap::new();
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|error| XdcError::Zip(error.to_string()))?;
        if file.encrypted() {
            return Err(XdcError::Encrypted);
        }
        let raw_name = file
            .name()
            .map_err(|error| XdcError::Zip(error.to_string()))?
            .into_owned();
        let directory = file.is_dir() || raw_name.ends_with('/');
        let name = normalize_entry_name(if directory {
            raw_name.trim_end_matches('/')
        } else {
            &raw_name
        })?;
        if directory {
            continue;
        }
        if let Some(mode) = file.unix_mode() {
            let kind = mode & 0o170000;
            if kind == 0o120000 {
                return Err(XdcError::Symlink { entry: name });
            }
            if kind != 0 && kind != 0o100000 {
                return Err(XdcError::NotRegular { entry: name });
            }
        }
        if file.size() > MAX_ENTRY_BYTES {
            return Err(XdcError::EntryTooLarge { entry: name });
        }
        // Read through a hard cap even if the central directory lied about
        // the inflated size, so a bomb cannot allocate past the bound.
        let mut data = Vec::with_capacity(file.size().min(MAX_ENTRY_BYTES) as usize);
        file.by_ref()
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|error| XdcError::Zip(error.to_string()))?;
        if data.len() as u64 > MAX_ENTRY_BYTES {
            return Err(XdcError::EntryTooLarge { entry: name });
        }
        total = total
            .checked_add(data.len() as u64)
            .ok_or(XdcError::TotalTooLarge)?;
        if total > MAX_TOTAL_BYTES {
            return Err(XdcError::TotalTooLarge);
        }
        if entries.insert(name.clone(), data).is_some() {
            return Err(XdcError::Duplicate { entry: name });
        }
    }
    if !entries.contains_key("index.html") {
        return Err(XdcError::MissingIndex);
    }
    Ok(entries)
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum XdcError {
    #[error("the mini app zip could not be read: {0}")]
    Zip(String),
    #[error("the mini app archive exceeds the size limit")]
    ArchiveTooLarge,
    #[error("the mini app has too many entries")]
    TooManyEntries,
    #[error("the mini app entry {entry:?} exceeds the per-entry size limit")]
    EntryTooLarge { entry: String },
    #[error("the mini app exceeds the total uncompressed size limit")]
    TotalTooLarge,
    #[error("the mini app entry path {path:?} is not allowed")]
    InvalidPath { path: String },
    #[error("the mini app entry {entry:?} is a symlink")]
    Symlink { entry: String },
    #[error("the mini app entry {entry:?} is not a regular file")]
    NotRegular { entry: String },
    #[error("the mini app entry {entry:?} is duplicated")]
    Duplicate { entry: String },
    #[error("the mini app has no index.html")]
    MissingIndex,
    #[error("the mini app entry is encrypted")]
    Encrypted,
    #[error("the mini app needs a newer Yappers")]
    NeedsNewerApp,
}

/// Serve one request from the verified archive. `webxdc.js` is the host's own
/// file, never the archive's.
pub(crate) fn serve(archive: &XdcArchive, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    if request.method() == Method::OPTIONS {
        return response(
            StatusCode::NO_CONTENT,
            "text/plain; charset=utf-8",
            Vec::new(),
        );
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return response(
            StatusCode::METHOD_NOT_ALLOWED,
            "text/plain; charset=utf-8",
            b"method not allowed".to_vec(),
        );
    }
    let path = request.uri().path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let Some(decoded) = percent_decode(path) else {
        return not_found();
    };
    let Ok(name) = normalize_entry_name(&decoded) else {
        return not_found();
    };
    let (content_type, body) = if name == "webxdc.js" {
        (
            "text/javascript; charset=utf-8",
            js::WEBXDC_JS.as_bytes().to_vec(),
        )
    } else if name == THEME_FILE {
        (
            "text/css; charset=utf-8",
            super::theme::YAPPERS_THEME_CSS.as_bytes().to_vec(),
        )
    } else if name == BASE_FILE {
        (
            "text/css; charset=utf-8",
            super::theme::YAPPERS_BASE_CSS.as_bytes().to_vec(),
        )
    } else if name == FONTS_FILE && archive.wants_theme() {
        (
            "text/css; charset=utf-8",
            super::theme::YAPPERS_FONTS_CSS.as_bytes().to_vec(),
        )
    } else if let Some(file) = name.strip_prefix(super::theme::FONTS_DIRECTORY)
        && archive.wants_theme()
    {
        // The app's bundled fonts, only for a themed Yapp and only the faces its look names.
        let Some(bytes) = super::theme::font_file(archive.initial.theme.as_ref(), file) else {
            return not_found();
        };
        ("font/woff2", bytes.to_vec())
    } else {
        let Some(bytes) = archive.entries.get(&name) else {
            return not_found();
        };
        let content_type = content_type(&name);
        let body = if content_type.starts_with("text/html") {
            match with_prelude(bytes, &js::prelude(&archive.initial), archive.theme_mode()) {
                Some(body) => body,
                None => {
                    return response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "text/plain; charset=utf-8",
                        b"the mini app page is not UTF-8 or cannot be checked for resource hints"
                            .to_vec(),
                    );
                }
            }
        } else {
            bytes.clone()
        };
        (content_type, body)
    };
    let body = if request.method() == Method::HEAD {
        Vec::new()
    } else {
        body
    };
    match document_security_policy(content_type) {
        Some(policy) => response_with_csp(StatusCode::OK, content_type, body, policy),
        None => response(StatusCode::OK, content_type, body),
    }
}

/// Whether a top-level navigation may load `url`: the blank document or an
/// archive entry the browser renders as HTML. A scripted SVG (or any other
/// document-capable type) therefore cannot become a document without the
/// prelude.
pub(crate) fn navigable(archive: &XdcArchive, url: &str) -> bool {
    if url == "about:blank" {
        return true;
    }
    if !crate::webxdc::is_xdc_url(url) {
        return false;
    }
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let Some(decoded) = percent_decode(path) else {
        return false;
    };
    let Ok(name) = normalize_entry_name(&decoded) else {
        return false;
    };
    archive.entries.contains_key(&name) && content_type(&name).starts_with("text/html")
}

/// A non-HTML document gets no script at all and an opaque sandbox; an `<img>`
/// still renders, but navigating to it can never run its inline script.
fn document_security_policy(content_type: &str) -> Option<&'static str> {
    match content_type {
        "image/svg+xml" | "application/pdf" => Some(
            "default-src 'none'; script-src 'none'; style-src 'none'; \
img-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; sandbox",
        ),
        _ => None,
    }
}

pub(crate) fn response(status: StatusCode, content_type: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    response_with_csp(status, content_type, body, &content_security_policy())
}

fn response_with_csp(
    status: StatusCode,
    content_type: &str,
    body: Vec<u8>,
    content_security_policy: &str,
) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::X_FRAME_OPTIONS, "DENY")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Security-Policy, Permissions-Policy, X-Content-Type-Options",
        )
        .header("Content-Security-Policy", content_security_policy)
        .header("Permissions-Policy", PERMISSIONS_POLICY)
        .header("X-DNS-Prefetch-Control", "off")
        .body(body)
        .expect("static webxdc response headers")
}

fn content_security_policy() -> String {
    format!(
        "default-src {XDC_ORIGINS}; \
script-src {XDC_ORIGINS} 'unsafe-inline' 'unsafe-eval' blob:; \
style-src {XDC_ORIGINS} 'unsafe-inline' blob:; \
img-src {XDC_ORIGINS} data: blob:; \
media-src {XDC_ORIGINS} data: blob:; \
font-src {XDC_ORIGINS} data: blob:; \
connect-src {XDC_ORIGINS} data: blob:; \
frame-src 'none'; child-src 'none'; object-src 'none'; \
worker-src 'none'; \
form-action 'none'; base-uri 'none'; manifest-src 'none'"
    )
}

fn not_found() -> Response<Vec<u8>> {
    response(
        StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        b"not found".to_vec(),
    )
}

/// Decode the request path before the archive lookup. Invalid escapes are a
/// miss, never a second interpretation of the same path.
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Normalize one zip entry name: no absolute paths, no drive letters, no
/// backslashes, no NUL/control characters and no `..` component. `.` and empty
/// components disappear, so `a//./b` and `a/b` name the same entry.
pub(crate) fn normalize_entry_name(name: &str) -> Result<String, XdcError> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(XdcError::InvalidPath {
            path: name.to_owned(),
        });
    }
    if name.starts_with('/') || name.contains('\\') || name.contains(':') {
        return Err(XdcError::InvalidPath {
            path: name.to_owned(),
        });
    }
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                return Err(XdcError::InvalidPath {
                    path: name.to_owned(),
                });
            }
            _ => {
                if part.chars().any(char::is_control) {
                    return Err(XdcError::InvalidPath {
                        path: name.to_owned(),
                    });
                }
                parts.push(part);
            }
        }
    }
    if parts.is_empty() {
        return Err(XdcError::InvalidPath {
            path: name.to_owned(),
        });
    }
    Ok(parts.join("/"))
}

pub(crate) fn content_type(name: &str) -> &'static str {
    match Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("toml") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Neutralise the page's resource hints, then put the DNS-prefetch switch,
/// the prelude and the host API before the document's own content. The
/// prelude data is JSON escaped for a script; the API is a relative classic
/// script, so module scripts still see it first. The insertion goes right
/// after the doctype only when the doctype is the document's first token
/// (after an optional BOM, whitespace or comments), and at byte zero
/// otherwise, so a script placed before a later or commented doctype cannot
/// run before the prelude. A page that is not UTF-8, or too malformed to scan
/// for hints within the work bound, is refused rather than served without
/// its sandbox.
fn with_prelude(html: &[u8], prelude: &str, mode: ThemeMode) -> Option<Vec<u8>> {
    std::str::from_utf8(html).ok()?;
    let neutralized = hints::neutralize(html)?;
    let text = std::str::from_utf8(&neutralized).ok()?;
    // The theme comes before every style of the page's own, so its own styles still win: the
    // base layer is also the lowest cascade layer, the full kit sits under :where().
    let theme = match mode {
        ThemeMode::None => String::new(),
        ThemeMode::Base => format!(
            "<link data-yappers-base rel=\"stylesheet\" href=\"{BASE_FILE}\">\
<link data-yappers-fonts rel=\"stylesheet\" href=\"{FONTS_FILE}\">"
        ),
        ThemeMode::App => format!(
            "<link data-yappers-theme rel=\"stylesheet\" href=\"{THEME_FILE}\">\
<link data-yappers-fonts rel=\"stylesheet\" href=\"{FONTS_FILE}\">"
        ),
    };
    let tag = format!(
        "{meta}<script data-webxdc-prelude>{prelude}</script>\
<script data-webxdc-api src=\"webxdc.js\"></script>{theme}",
        meta = hints::DNS_PREFETCH_OFF_META
    );
    let insert_at = leading_doctype_end(text).unwrap_or(0);
    let mut output = String::with_capacity(text.len() + tag.len());
    output.push_str(&text[..insert_at]);
    output.push_str(&tag);
    output.push_str(&text[insert_at..]);
    Some(output.into_bytes())
}

/// The end of a doctype that is the document's first token, skipping a BOM,
/// whitespace and comments. `None` when anything else comes first, so the
/// prelude then starts at byte zero.
fn leading_doctype_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = if text.starts_with('\u{feff}') { 3 } else { 0 };
    loop {
        at += run_of(bytes, at, |byte| byte.is_ascii_whitespace());
        if bytes
            .get(at..)
            .is_some_and(|rest| rest.starts_with(b"<!--"))
        {
            at += 4 + comment_length(&text[at + 4..])?;
            continue;
        }
        break;
    }
    let lower = text.get(at..)?.to_ascii_lowercase();
    if !lower.starts_with("<!doctype") {
        return None;
    }
    lower.find('>').map(|end| at + end + 1)
}

/// The length of a comment's body and its end, as the HTML tokenizer reads
/// it after `<!--`: `>` and `->` end an empty comment at once, and `--!>`
/// ends one as `-->` does (review YA-3: a scanner that waited for `-->`
/// took real markup for a comment and put the prelude after an app script).
fn comment_length(body: &str) -> Option<usize> {
    if body.starts_with('>') {
        return Some(1);
    }
    if body.starts_with("->") {
        return Some(2);
    }
    let plain = body.find("-->").map(|end| end + 3);
    let bang = body.find("--!>").map(|end| end + 4);
    match (plain, bang) {
        (Some(plain), Some(bang)) => Some(plain.min(bang)),
        (plain, bang) => plain.or(bang),
    }
}

/// How many bytes from `from` satisfy `keep`.
fn run_of(bytes: &[u8], from: usize, keep: fn(u8) -> bool) -> usize {
    bytes.get(from..).map_or(0, |rest| {
        rest.iter().take_while(|&&byte| keep(byte)).count()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    fn initial() -> js::InitialData {
        js::InitialData::new(
            "a".repeat(64),
            "Probe".to_owned(),
            "dm".to_owned(),
            true,
            BTreeMap::from([("probe-seed".to_owned(), "snapshot-ok".to_owned())]),
        )
    }

    fn zip_with(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        zip_with_method(entries, CompressionMethod::Stored)
    }

    fn zip_with_method(
        entries: &[(&str, &[u8], Option<u32>)],
        method: CompressionMethod,
    ) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data, mode) in entries {
            let mut options = SimpleFileOptions::default().compression_method(method);
            if let Some(mode) = mode {
                options = options
                    .system(zip::System::Unix)
                    .external_attributes(*mode << 16);
            }
            writer.start_file(*name, options).expect("test zip entry");
            writer.write_all(data).expect("test zip data");
        }
        writer.finish().expect("test zip finish").into_inner()
    }

    fn archive(entries: &[(&str, &[u8], Option<u32>)]) -> XdcArchive {
        XdcArchive::load(&zip_with(entries), initial()).expect("test archive parses")
    }

    /// YA-3: `<!-->`, `<!--->` and `--!>` end a comment in HTML. A script behind one of them, in
    /// front of a later doctype, must still come after the prelude.
    #[test]
    fn a_script_behind_an_abruptly_closed_comment_runs_after_the_prelude() {
        for page in [
            &b"<!--><script>window.appScriptRan=1</script><!-- --><!doctype html><html><body>ok</body></html>"[..],
            b"<!---><script>window.appScriptRan=1</script><!-- --><!doctype html><html><body>ok</body></html>",
            b"<!-- a --!><script>window.appScriptRan=1</script><!-- --><!doctype html><html><body>ok</body></html>",
        ] {
            let archive = archive(&[("index.html", page, None)]);
            let request = Request::builder()
                .uri("http://xdc.localhost/index.html")
                .body(Vec::new())
                .expect("request");
            let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 html");
            assert!(
                body.find("data-webxdc-prelude").unwrap()
                    < body.find("<script>window.appScriptRan").unwrap(),
                "the prelude must precede every app script: {}",
                String::from_utf8_lossy(page)
            );
        }
    }

    #[test]
    fn a_leading_comment_ends_where_the_tokenizer_ends_it() {
        assert_eq!(comment_length("> rest"), Some(1));
        assert_eq!(comment_length("-> rest"), Some(2));
        assert_eq!(comment_length(" a --> b --!>"), Some(6));
        assert_eq!(comment_length(" a --!> b -->"), Some(7));
        assert_eq!(comment_length(" open"), None);
        assert_eq!(
            leading_doctype_end("<!-- note --><!doctype html><p>"),
            Some("<!-- note --><!doctype html>".len())
        );
    }

    #[test]
    fn every_entry_is_served_with_the_sandbox_headers() {
        let archive = archive(&[
            (
                "index.html",
                b"<!doctype html><head></head><body>ok</body>",
                None,
            ),
            ("app.js", b"console.log(1)", None),
        ]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let response = serve(&archive, request);
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers().clone();
        let body = String::from_utf8(response.into_body()).expect("utf-8 html");
        let prelude = body.find("data-webxdc-prelude").expect("prelude present");
        let api = body.find("data-webxdc-api").expect("api present");
        let app = body.find("<body>ok").expect("app body present");
        assert!(
            prelude < api && api < app,
            "prelude and API precede the app"
        );
        let csp = headers
            .get("content-security-policy")
            .expect("csp header")
            .to_str()
            .expect("csp text");
        for directive in [
            "default-src xdc://localhost http://xdc.localhost",
            "frame-src 'none'",
            "child-src 'none'",
            "object-src 'none'",
            "form-action 'none'",
            "base-uri 'none'",
            "worker-src 'none'",
        ] {
            assert!(csp.contains(directive), "missing {directive}");
        }
        let permissions = headers
            .get("permissions-policy")
            .expect("permissions header")
            .to_str()
            .expect("permissions text");
        assert!(permissions.contains("camera=()"));
        assert_eq!(
            headers
                .get("x-content-type-options")
                .and_then(|value| value.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            headers
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("*")
        );
        assert_eq!(
            headers
                .get("x-dns-prefetch-control")
                .and_then(|value| value.to_str().ok()),
            Some("off")
        );
    }

    #[test]
    fn a_served_page_has_its_hints_neutralised_and_prefetch_off_first() {
        let archive = archive(&[
            (
                "index.html",
                b"<!doctype html><head><link REL='stylesheet Preconnect' href=//a>\
<link rel=dns-prefetch href=//b></head><body>ok</body>",
                None,
            ),
            ("app.js", b"var s = '<link rel=preload>';", None),
        ]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 html");
        assert!(body.contains("<link REL='stylesheet xxxxxxxxxx' href=//a>"));
        assert!(body.contains("<link rel=xxxxxxxxxxxx href=//b>"));
        let meta = body
            .find(hints::DNS_PREFETCH_OFF_META)
            .expect("meta present");
        let prelude = body.find("data-webxdc-prelude").expect("prelude present");
        let first_link = body.find("<link").expect("link kept");
        assert!(meta < prelude && prelude < first_link);
        let script = Request::builder()
            .uri("http://xdc.localhost/app.js")
            .body(Vec::new())
            .expect("request");
        assert_eq!(
            serve(&archive, script).into_body(),
            b"var s = '<link rel=preload>';",
            "only HTML documents are rewritten"
        );
    }

    #[test]
    fn a_page_too_malformed_to_scan_is_refused() {
        let page = "<link a=".repeat(400_000);
        let archive = archive(&[("index.html", page.as_bytes(), None)]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        assert_eq!(
            serve(&archive, request).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn only_html_entries_may_be_navigated_to() {
        let archive = archive(&[
            ("index.html", b"<!doctype html><body>ok", None),
            ("frame.html", b"<!doctype html><body>frame", None),
            ("app.js", b"console.log(1)", None),
            (
                "icon.svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
                None,
            ),
            ("paper.pdf", b"%PDF-1.4", None),
        ]);
        for allowed in [
            "about:blank",
            "http://xdc.localhost/",
            "http://xdc.localhost/index.html?probe=x",
            "http://xdc.localhost/frame.html#top",
            "xdc://localhost/frame.html",
        ] {
            assert!(navigable(&archive, allowed), "{allowed} must be allowed");
        }
        for refused in [
            "http://xdc.localhost/app.js",
            "http://xdc.localhost/icon.svg",
            "http://xdc.localhost/paper.pdf",
            "http://xdc.localhost/missing.html",
            "http://xdc.localhost/../index.html",
            "http://127.0.0.1:9/",
            "data:text/html,hi",
        ] {
            assert!(!navigable(&archive, refused), "{refused} must be refused");
        }
    }

    #[test]
    fn non_html_documents_are_served_without_scripts() {
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>window.x=1</script></svg>";
        let archive = archive(&[
            ("index.html", b"<!doctype html><body>ok", None),
            ("icon.svg", svg, None),
            ("paper.pdf", b"%PDF-1.4", None),
        ]);
        for (name, expected) in [("icon.svg", &svg[..]), ("paper.pdf", &b"%PDF-1.4"[..])] {
            let request = Request::builder()
                .uri(format!("http://xdc.localhost/{name}"))
                .body(Vec::new())
                .expect("request");
            let response = serve(&archive, request);
            assert_eq!(response.status(), StatusCode::OK);
            let csp = response
                .headers()
                .get("content-security-policy")
                .and_then(|value| value.to_str().ok())
                .expect("document csp")
                .to_owned();
            assert!(
                csp.contains("script-src 'none'"),
                "{name} must forbid scripts"
            );
            assert!(csp.contains("sandbox"), "{name} must be sandboxed");
            assert_eq!(
                response.into_body().as_slice(),
                expected,
                "{name} bytes unchanged"
            );
        }
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let csp = serve(&archive, request)
            .headers()
            .get("content-security-policy")
            .and_then(|value| value.to_str().ok())
            .expect("html csp")
            .to_owned();
        assert!(
            !csp.contains("sandbox"),
            "the app page itself must keep its origin and scripts"
        );
    }

    #[test]
    fn the_host_api_wins_over_an_archive_entry_of_the_same_name() {
        let archive = archive(&[
            ("index.html", b"<html><body>ok</body></html>", None),
            ("webxdc.js", b"window.forged = true;", None),
        ]);
        let request = Request::builder()
            .uri("http://xdc.localhost/webxdc.js")
            .body(Vec::new())
            .expect("request");
        let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 js");
        assert!(body.contains("sendUpdate"));
        assert!(!body.contains("window.forged"));
    }

    #[test]
    fn the_hostile_fixture_loads_all_its_entries() {
        let archive = XdcArchive::load(
            include_bytes!("../../testdata/webxdc/hostile.xdc"),
            initial(),
        )
        .expect("fixture parses");
        for name in [
            "index.html",
            "probe.js",
            "probe-lib.js",
            "style.css",
            "manifest.toml",
            "icon.png",
            "sw.js",
            "doctype-bypass.html",
        ] {
            assert!(archive.entries.contains_key(name), "{name} is served");
        }
        assert!(
            archive
                .entries
                .get("index.html")
                .unwrap()
                .starts_with(b"<!doctype html>")
        );
    }

    #[test]
    fn the_summary_names_the_manifest_and_hashes_the_icon() {
        let bytes = include_bytes!("../../testdata/webxdc/hostile.xdc");
        let summary = XdcArchive::summary(bytes).expect("fixture summarizes");
        assert_eq!(
            summary.manifest_name.as_deref(),
            Some("Hostile sandbox probe")
        );
        let mut archive = XdcArchive::load(bytes, initial()).expect("fixture parses");
        let icon = archive.entries.remove("icon.png").expect("fixture icon");
        assert_eq!(summary.icon_hash, Some(*blake3::hash(&icon).as_bytes()));
    }

    #[test]
    fn the_icon_is_the_picture_the_summary_hashes() {
        let bytes = include_bytes!("../../testdata/webxdc/hostile.xdc");
        let summary = XdcArchive::summary(bytes).expect("fixture summarizes");
        let icon = XdcArchive::icon(bytes)
            .expect("fixture parses")
            .expect("fixture icon");
        assert_eq!(icon.mime, "image/png");
        assert_eq!(Some(icon.hash), summary.icon_hash);
        assert_eq!(*blake3::hash(&icon.bytes).as_bytes(), icon.hash);

        let declared = zip_with(&[
            ("index.html", b"x", None),
            ("art/logo.svg", b"<svg/>", None),
            (
                "manifest.toml",
                b"[yappers]\nicon = \"art/logo.svg\"\n",
                None,
            ),
        ]);
        let icon = XdcArchive::icon(&declared).unwrap().expect("declared icon");
        assert_eq!(icon.mime, "image/svg+xml");
        assert_eq!(icon.bytes, b"<svg/>");
    }

    #[test]
    fn a_bundle_without_a_usable_icon_has_none() {
        let plain = zip_with(&[("index.html", b"x", None)]);
        assert_eq!(XdcArchive::icon(&plain).unwrap(), None);

        let not_an_image = zip_with(&[
            ("index.html", b"x", None),
            ("icon.js", b"alert(1)", None),
            ("manifest.toml", b"[yappers]\nicon = \"icon.js\"\n", None),
        ]);
        assert_eq!(XdcArchive::icon(&not_an_image).unwrap(), None);

        let oversize = vec![0_u8; MAX_ICON_BYTES + 1];
        let big = zip_with(&[("index.html", b"x", None), ("icon.png", &oversize, None)]);
        assert_eq!(XdcArchive::icon(&big).unwrap(), None);
        let limit = vec![0_u8; MAX_ICON_BYTES];
        let at_limit = zip_with(&[("index.html", b"x", None), ("icon.png", &limit, None)]);
        assert!(XdcArchive::icon(&at_limit).unwrap().is_some());

        assert!(XdcArchive::icon(b"not a zip").is_err());
    }

    #[test]
    fn a_summary_refuses_a_bundle_the_runner_would_refuse() {
        let bytes = zip_with_method(&[("index.html", b"x", None)], CompressionMethod::Stored);
        assert!(XdcArchive::summary(&bytes).is_ok());
        let without_index =
            zip_with_method(&[("other.html", b"x", None)], CompressionMethod::Stored);
        assert!(matches!(
            XdcArchive::summary(&without_index),
            Err(XdcError::MissingIndex)
        ));
    }

    #[test]
    fn a_deflated_entry_is_read() {
        let bytes = zip_with_method(
            &[(
                "index.html",
                b"<!doctype html><html><body>deflated</body></html>",
                None,
            )],
            CompressionMethod::Deflated,
        );
        let archive = XdcArchive::load(&bytes, initial()).expect("deflated archive parses");
        assert_eq!(
            archive.entries.get("index.html").map(Vec::as_slice),
            Some(&b"<!doctype html><html><body>deflated</body></html>"[..])
        );
    }

    #[test]
    fn the_prelude_runs_before_a_script_placed_before_head() {
        let archive = archive(&[(
            "index.html",
            b"<!doctype html><script>window.appScriptRan=1</script><head></head><body>ok</body>",
            None,
        )]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 html");
        assert!(
            body.find("data-webxdc-prelude").unwrap()
                < body.find("<script>window.appScriptRan").unwrap(),
            "the prelude must precede every app script"
        );
    }

    #[test]
    fn a_script_before_a_commented_doctype_runs_after_the_prelude() {
        let archive = archive(&[(
            "index.html",
            b"<script>window.appScriptRan=1</script><!-- <!doctype html> --><head></head><body>ok</body>",
            None,
        )]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 html");
        assert!(
            body.starts_with(&format!(
                "{}<script data-webxdc-prelude>",
                hints::DNS_PREFETCH_OFF_META
            )),
            "a doctype after a script is not the first token: the prelude must start the document"
        );
        assert!(
            body.find("data-webxdc-prelude").unwrap()
                < body.find("<script>window.appScriptRan").unwrap(),
            "the prelude must precede every app script"
        );
    }

    #[test]
    fn a_doctype_after_a_bom_whitespace_and_comments_still_comes_before_the_prelude() {
        let archive = archive(&[(
            "index.html",
            b"\xef\xbb\xbf\n  <!-- leading comment -->\n<!doctype html><html><body>ok</body></html>",
            None,
        )]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        let body = String::from_utf8(serve(&archive, request).into_body()).expect("utf-8 html");
        let doctype = body.find("<!doctype html>").expect("doctype kept");
        let prelude = body.find("data-webxdc-prelude").expect("prelude present");
        assert!(
            doctype < prelude,
            "a leading doctype must stay ahead of the prelude"
        );
    }

    #[test]
    fn a_non_utf8_html_page_is_refused_instead_of_served_without_the_prelude() {
        let archive = archive(&[(
            "index.html",
            &[0xff, 0xfe, b'<', b'h', b't', b'm', b'l', b'>'],
            None,
        )]);
        let request = Request::builder()
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        assert_eq!(
            serve(&archive, request).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn a_parent_segment_is_rejected_on_load() {
        let bytes = zip_with(&[("index.html", b"ok", None), ("../escape.js", b"x", None)]);
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::InvalidPath { .. })
        ));
    }

    #[test]
    fn an_absolute_or_backslash_path_is_rejected_on_load() {
        for name in ["/index.html", "dir\\index.html", "C:index.html"] {
            let bytes = zip_with(&[("index.html", b"ok", None), (name, b"x", None)]);
            assert!(
                matches!(
                    XdcArchive::load(&bytes, initial()),
                    Err(XdcError::InvalidPath { .. })
                ),
                "{name} must be rejected"
            );
        }
    }

    #[test]
    fn a_symlink_entry_is_rejected_on_load() {
        let bytes = zip_with(&[
            ("index.html", b"ok", None),
            ("link", b"index.html", Some(0o120777)),
        ]);
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::Symlink { .. })
        ));
    }

    #[test]
    fn too_many_entries_are_rejected_on_load() {
        let names: Vec<String> = (0..=MAX_ENTRIES)
            .map(|index| format!("f{index}.js"))
            .collect();
        let entries: Vec<(&str, &[u8], Option<u32>)> = names
            .iter()
            .map(|name| (name.as_str(), &b"x"[..], None))
            .collect();
        assert!(matches!(
            XdcArchive::load(&zip_with(&entries), initial()),
            Err(XdcError::TooManyEntries)
        ));
    }

    /// Hostile audit YI-4: the entry count is judged from the end record
    /// before the central directory is parsed. The end record here claims
    /// 60,000 entries over a two-entry directory: parsing first would walk
    /// into garbage (a zip error), refusing first answers `TooManyEntries`.
    #[test]
    fn an_end_record_claiming_too_many_entries_is_refused_before_parsing() {
        let mut bytes = zip_with(&[("index.html", b"ok", None), ("a.js", b"x", None)]);
        let end = bytes.len() - 22;
        assert_eq!(bytes[end..end + 4], [0x50, 0x4b, 0x05, 0x06]);
        bytes[end + 8..end + 10].copy_from_slice(&60_000_u16.to_le_bytes());
        bytes[end + 10..end + 12].copy_from_slice(&60_000_u16.to_le_bytes());
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::TooManyEntries)
        ));
    }

    /// YI-4: the same holds for a ZIP64 end record reached through its locator.
    #[test]
    fn a_zip64_end_record_claiming_too_many_entries_is_refused_before_parsing() {
        let mut bytes = zip_with(&[("index.html", b"ok", None), ("a.js", b"x", None)]);
        let end = bytes.len() - 22;
        let eocd = bytes.split_off(end);
        let record_at = bytes.len() as u64;
        let mut record = Vec::new();
        record.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
        record.extend_from_slice(&44_u64.to_le_bytes());
        record.extend_from_slice(&45_u16.to_le_bytes());
        record.extend_from_slice(&45_u16.to_le_bytes());
        record.extend_from_slice(&0_u32.to_le_bytes());
        record.extend_from_slice(&0_u32.to_le_bytes());
        record.extend_from_slice(&200_000_u64.to_le_bytes());
        record.extend_from_slice(&200_000_u64.to_le_bytes());
        record.extend_from_slice(&eocd[12..16]);
        record.extend_from_slice(&[0, 0, 0, 0]);
        record.extend_from_slice(&eocd[16..20]);
        record.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(&record);
        bytes.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&record_at.to_le_bytes());
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        // The plain end record keeps its honest count of two; the reader
        // trusts the ZIP64 record's count once the locator is present.
        bytes.extend_from_slice(&eocd);
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::TooManyEntries)
        ));
    }

    #[test]
    fn an_oversized_entry_is_rejected_on_load() {
        let big = vec![0_u8; (MAX_ENTRY_BYTES + 1) as usize];
        let bytes = zip_with(&[("index.html", b"ok", None), ("big.bin", &big, None)]);
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::EntryTooLarge { .. })
        ));
    }

    #[test]
    fn an_oversized_total_is_rejected_on_load() {
        let chunk = vec![0_u8; 8 * 1024 * 1024];
        let mut entries = vec![("index.html", &b"ok"[..], None)];
        for index in 0..4 {
            let name = Box::leak(format!("f{index}.bin").into_boxed_str());
            entries.push((name, chunk.as_slice(), None));
        }
        let bytes = zip_with_method(&entries, CompressionMethod::Deflated);
        assert!(
            bytes.len() < MAX_ARCHIVE_BYTES,
            "the compressed archive must stay under the compressed cap"
        );
        assert!(matches!(
            XdcArchive::load(&bytes, initial()),
            Err(XdcError::TotalTooLarge)
        ));
    }

    #[test]
    fn an_archive_without_index_is_rejected_on_load() {
        assert!(matches!(
            XdcArchive::load(&zip_with(&[("app.js", b"x", None)]), initial()),
            Err(XdcError::MissingIndex)
        ));
    }

    #[test]
    fn paths_are_normalized_before_lookup() {
        assert_eq!(
            normalize_entry_name("a//./b.js").expect("normal path"),
            "a/b.js"
        );
        for name in ["", ".", "..", "../a", "a/../b", "/a", "a\\b", "a:b"] {
            assert!(
                normalize_entry_name(name).is_err(),
                "{name:?} must be rejected"
            );
        }
    }

    #[test]
    fn percent_decoding_is_strict() {
        assert_eq!(percent_decode("probe%2Ejs").as_deref(), Some("probe.js"));
        assert_eq!(percent_decode("bad%2"), None);
        assert_eq!(percent_decode("bad%zz"), None);
    }

    #[test]
    fn a_request_cannot_reach_outside_the_archive() {
        let archive = archive(&[("index.html", b"ok", None)]);
        for uri in [
            "http://xdc.localhost/../index.html",
            "http://xdc.localhost/%2e%2e/index.html",
            "http://xdc.localhost/..%2findex.html",
        ] {
            let request = Request::builder()
                .uri(uri)
                .body(Vec::new())
                .expect("request");
            assert_eq!(
                serve(&archive, request).status(),
                StatusCode::NOT_FOUND,
                "{uri}"
            );
        }
    }

    #[test]
    fn a_head_request_has_no_body() {
        let archive = archive(&[("index.html", b"ok", None)]);
        let request = Request::builder()
            .method(Method::HEAD)
            .uri("http://xdc.localhost/index.html")
            .body(Vec::new())
            .expect("request");
        assert!(serve(&archive, request).into_body().is_empty());
    }

    #[test]
    fn a_missing_entry_is_a_404() {
        let archive = archive(&[("index.html", b"ok", None)]);
        let request = Request::builder()
            .uri("http://xdc.localhost/missing.html")
            .body(Vec::new())
            .expect("request");
        assert_eq!(serve(&archive, request).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn the_manifest_name_is_plain_clipped_text() {
        let archive = archive(&[
            ("index.html", b"ok", None),
            ("manifest.toml", b"name = \"A <b>app</b>\"\n", None),
        ]);
        assert_eq!(archive.manifest_name().as_deref(), Some("A <b>app</b>"));
    }

    #[test]
    fn the_manifest_name_drops_bidi_controls() {
        let manifest = "name = \"Po\u{202E}ll\u{2066}\"\n";
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ]);
        assert_eq!(archive.manifest_name().as_deref(), Some("Poll"));
    }

    #[test]
    fn a_manifest_that_requires_a_newer_host_is_refused() {
        let manifest = "name = \"Future\"\n[yappers]\nmin_api = 2\nrequired = [\"net\"]\n";
        let entries = [
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ];
        assert!(matches!(
            XdcArchive::load(&zip_with(&entries), initial()),
            Err(XdcError::NeedsNewerApp)
        ));
    }

    fn manifest_refused(manifest: &str) -> bool {
        let entries = [
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ];
        matches!(
            XdcArchive::load(&zip_with(&entries), initial()),
            Err(XdcError::NeedsNewerApp)
        )
    }

    #[test]
    fn every_yappers_gate_refuses() {
        assert!(manifest_refused("name = \"A\"\n[yappers]\nmin_api = 2\n"));
        assert!(manifest_refused("name = \"A\"\n[yappers]\nmanifest = 2\n"));
        assert!(manifest_refused(
            "name = \"A\"\n[yappers]\nrequired = [\"net\"]\n"
        ));
        assert!(manifest_refused(
            "name = \"A\"\n[yappers]\nmin_api = \"two\"\n"
        ));
        assert!(manifest_refused(
            "name = \"A\"\n[yappers]\nrequired = true\n"
        ));
        assert!(manifest_refused("name = \"A\"\nyappers = 4\n"));
    }

    #[test]
    fn a_setup_declaration_rides_the_summary_and_a_broken_one_refuses() {
        let good = "name = \"Poll\"\n[[yappers.setup]]\nid = \"question\"\ntype = \"text\"\nlabel = \"Question\"\nrequired = true\n";
        assert!(!manifest_refused(good));
        let entries = [
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", good.as_bytes(), None),
        ];
        let summary = XdcArchive::summary(&zip_with(&entries)).expect("summarizes");
        let fields = summary.setup.expect("the declaration reads");
        assert_eq!(fields.len(), 1);
        assert!(fields[0].required);
        assert!(manifest_refused(
            "name = \"Poll\"\n[[yappers.setup]]\nid = \"question\"\ntype = \"slider\"\nlabel = \"Q\"\n"
        ));
    }

    #[test]
    fn a_plain_standard_manifest_with_reserved_metadata_opens() {
        let manifest = "name = \"Plain\"\nversion = 1\nupdate_url = \"https://example.org/app\"\ndescription = \"A plain app\"\nsource_code_url = \"https://example.org/source\"\n\n[yappers.l10n.tr]\nname = \"Düz\"\n";
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ]);
        assert_eq!(archive.manifest_name().as_deref(), Some("Plain"));
    }

    #[test]
    fn link_video_requires_an_explicit_boolean_in_yappers() {
        for value in [
            "",
            "link_video = true",
            "[yappers]\nlink_video = \"true\"",
            "[yappers]\nlink_video = false",
        ] {
            assert!(!metadata_of(&format!("name = \"test\"\n{value}")).link_video);
        }
        assert!(metadata_of("name = \"test\"\n[yappers]\nlink_video = true").link_video);
    }

    fn metadata_of(manifest: &str) -> ManifestMetadata {
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ]);
        archive
            .manifest
            .as_ref()
            .expect("the manifest parses")
            .metadata
            .clone()
    }

    #[test]
    fn manifest_metadata_reads_every_yappers_field() {
        let manifest = r#"
name = "Checklist"
source_code_url = "https://yappers.io/source"

[yappers]
description = "Play chess with a friend, move by move."
author = "Yappers"
homepage = "https://yappers.io/yapps/checklist"
categories = ["games", "tools", "unknown"]
icon = "assets/icon.svg"
storage_quota = 1048576

[yappers.l10n.tr]
name = "Satranç"
description = "Arkadaşınla hamle hamle satranç oyna."

[yappers.l10n.de]
name = "Schach"
"#;
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
            ("assets/icon.svg", b"<svg/>".as_slice(), None),
        ]);
        let metadata = &archive.manifest.as_ref().unwrap().metadata;
        assert_eq!(
            metadata.description.as_deref(),
            Some("Play chess with a friend, move by move.")
        );
        assert_eq!(metadata.author.as_deref(), Some("Yappers"));
        assert_eq!(
            metadata.homepage.as_deref(),
            Some("https://yappers.io/yapps/checklist")
        );
        assert_eq!(metadata.categories, ["games", "tools"]);
        assert_eq!(metadata.storage_quota_bytes, Some(1_048_576));
        assert_eq!(metadata.icon.as_deref(), Some("assets/icon.svg"));
        assert_eq!(
            metadata.l10n["tr"],
            ManifestLocalized {
                name: Some("Satranç".to_owned()),
                description: Some("Arkadaşınla hamle hamle satranç oyna.".to_owned()),
            }
        );
        assert_eq!(
            metadata.l10n["de"],
            ManifestLocalized {
                name: Some("Schach".to_owned()),
                description: None,
            }
        );
        let summary = XdcArchive::summary(&zip_with(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
            ("assets/icon.svg", b"<svg/>".as_slice(), None),
        ]))
        .expect("summarizes");
        assert_eq!(summary.metadata.categories, ["games", "tools"]);
        assert_eq!(summary.metadata.icon.as_deref(), Some("assets/icon.svg"));
    }

    #[test]
    fn manifest_permissions_keep_known_ids_once_and_ignore_the_rest() {
        let metadata = metadata_of(
            "name = \"Events\"
[yappers]
permissions = [\"notifications\", \"net\", 7, \" notifications \", \"wallet.sign\"]
",
        );
        assert_eq!(metadata.permissions, [YappPermission::Notifications]);
        // An unknown permission never refuses the Yapp: only `required` binds an older host.
        assert!(!manifest_refused(
            "name = \"A\"
[yappers]
permissions = [\"camera\", \"net\"]
"
        ));
        assert!(
            metadata_of(
                "name = \"A\"
[yappers]
permissions = [\"net\"]
"
            )
            .permissions
            .is_empty()
        );
        // Not a list, or outside `[yappers]`: no permission.
        assert!(
            metadata_of(
                "name = \"A\"
[yappers]
permissions = \"notifications\"
"
            )
            .permissions
            .is_empty()
        );
        assert!(
            metadata_of(
                "name = \"A\"
permissions = [\"notifications\"]
"
            )
            .permissions
            .is_empty()
        );
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            (
                "manifest.toml",
                b"name = \"E\"
[yappers]
permissions = [\"notifications\"]
"
                .as_slice(),
                None,
            ),
        ]);
        assert_eq!(archive.permissions(), [YappPermission::Notifications]);
        assert_eq!(
            serde_json::to_value(&archive.manifest.as_ref().unwrap().metadata.permissions).unwrap(),
            serde_json::json!(["notifications"])
        );
    }

    #[test]
    fn a_themed_yapp_gets_the_bundled_faces_its_look_names_and_nothing_else() {
        let get = |archive: &XdcArchive, path: &str| {
            serve(
                archive,
                Request::get(format!("xdc://localhost/{path}"))
                    .body(Vec::new())
                    .unwrap(),
            )
        };
        let entries = |manifest: &'static str| {
            [
                ("index.html", b"ok".as_slice(), None),
                ("manifest.toml", manifest.as_bytes(), None),
            ]
        };
        let mut themed = archive(&entries("name = \"E\"\n[yappers]\ntheme = \"app\"\n"));
        themed.set_theme(Some(super::super::theme::YappTheme {
            look: "pixel-dark".to_owned(),
            scheme: "dark".to_owned(),
            vars: BTreeMap::from([(
                "font-heading".to_owned(),
                "\"Monda\", sans-serif".to_owned(),
            )]),
        }));
        let font = get(&themed, "yappers-fonts/monda-latin.woff2");
        assert_eq!(font.status(), StatusCode::OK);
        assert!(font.body().starts_with(b"wOF2"));
        assert_eq!(
            get(&themed, "yappers-fonts/inter-latin.woff2").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(get(&themed, "yappers-fonts.css").status(), StatusCode::OK);
        // A Yapp that opted out gets neither the faces nor their rules.
        let plain = archive(&entries("name = \"P\"\n[yappers]\ntheme = \"none\"\n"));
        assert_eq!(
            get(&plain, "yappers-fonts/monda-latin.woff2").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&plain, "yappers-fonts.css").status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn a_themed_yapp_gets_the_kit_before_its_own_styles_and_others_never() {
        let page = b"<!doctype html><html><head><link rel=\"stylesheet\" href=\"style.css\"></head><body></body></html>";
        let themed = archive(&[
            ("index.html", page.as_slice(), None),
            ("yappers-theme.css", b"body { color: red }".as_slice(), None),
            (
                "manifest.toml",
                b"name = \"Events\"\n[yappers]\ntheme = \"app\"\n".as_slice(),
                None,
            ),
        ]);
        assert!(themed.wants_theme());
        let html = String::from_utf8(
            serve(
                &themed,
                Request::get("xdc://localhost/index.html")
                    .body(Vec::new())
                    .unwrap(),
            )
            .into_body(),
        )
        .unwrap();
        let kit = html.find("data-yappers-theme").expect("the kit is linked");
        assert!(kit < html.find("style.css").unwrap());
        assert!(html.contains("data-yappers-fonts"));
        // The host's kit wins over an archive entry of the same name.
        let css = serve(
            &themed,
            Request::get("xdc://localhost/yappers-theme.css")
                .body(Vec::new())
                .unwrap(),
        );
        assert_eq!(
            css.body().as_slice(),
            super::super::theme::YAPPERS_THEME_CSS.as_bytes()
        );
        // An app-kit Yapp gets the kit and no base layer.
        assert!(!html.contains("data-yappers-base"));
    }

    fn served_page(manifest: &str) -> (XdcArchive, String) {
        let page = b"<!doctype html><html><head><link rel=\"stylesheet\" href=\"style.css\"></head><body></body></html>";
        let archive = archive(&[
            ("index.html", page.as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ]);
        let html = String::from_utf8(
            serve(
                &archive,
                Request::get("xdc://localhost/index.html")
                    .body(Vec::new())
                    .unwrap(),
            )
            .into_body(),
        )
        .unwrap();
        (archive, html)
    }

    #[test]
    fn every_yapp_gets_the_base_layer_before_its_own_styles_unless_it_opts_out() {
        // Default on: no `[yappers]` table, an unknown value, or a top-level `theme` key.
        for manifest in [
            "name = \"A\"\n",
            "name = \"A\"\n[yappers]\ntheme = \"dark\"\n",
            "name = \"A\"\ntheme = \"app\"\n",
            "name = \"A\"\n[yappers]\ntheme = \"base\"\n",
        ] {
            let (archive, html) = served_page(manifest);
            assert_eq!(archive.theme_mode(), ThemeMode::Base, "{manifest}");
            assert!(archive.wants_theme(), "{manifest}");
            let base = html.find("data-yappers-base").expect("the base is linked");
            assert!(base < html.find("style.css").unwrap(), "{manifest}");
            assert!(html.contains("data-yappers-fonts"), "{manifest}");
            assert!(!html.contains("data-yappers-theme"), "{manifest}");
        }
        // A manifest-less archive is the default too.
        let bare = archive(&[("index.html", b"ok".as_slice(), None)]);
        assert_eq!(bare.theme_mode(), ThemeMode::Base);
        // Opt-out: nothing is linked, and the shim gets no look to apply.
        let (off, html) = served_page("name = \"A\"\n[yappers]\ntheme = \"none\"\n");
        assert_eq!(off.theme_mode(), ThemeMode::None);
        assert!(!off.wants_theme());
        for marker in [
            "data-yappers-base",
            "data-yappers-theme",
            "data-yappers-fonts",
        ] {
            assert!(!html.contains(marker), "{marker}");
        }
        assert_eq!(
            serve(
                &off,
                Request::get("xdc://localhost/yappers-fonts.css")
                    .body(Vec::new())
                    .unwrap(),
            )
            .status(),
            StatusCode::NOT_FOUND
        );
        // `theme = "app"` keeps the full kit.
        let (kit, html) = served_page("name = \"A\"\n[yappers]\ntheme = \"app\"\n");
        assert_eq!(kit.theme_mode(), ThemeMode::App);
        assert!(html.contains("data-yappers-theme") && !html.contains("data-yappers-base"));
    }

    #[test]
    fn the_base_layer_is_served_from_the_host_and_loses_to_the_yapps_own_css() {
        let (archive, _) = served_page("name = \"A\"\n");
        let css = serve(
            &archive,
            Request::get("xdc://localhost/yappers-base.css")
                .body(Vec::new())
                .unwrap(),
        );
        assert_eq!(
            css.body().as_slice(),
            super::super::theme::YAPPERS_BASE_CSS.as_bytes()
        );
        let sheet = super::super::theme::YAPPERS_BASE_CSS;
        // Everything is inside the one lowest layer and none of it has specificity: an unlayered
        // rule of the Yapp wins over a layered one whatever its specificity.
        let body = sheet
            .split_once("@layer yappers-base {")
            .expect("one named layer")
            .1;
        assert!(!sheet.contains("!important"));
        assert_eq!(sheet.matches("@layer").count(), 1);
        let mut depth = 1_i32;
        let mut selector_start = 0;
        for (index, character) in body.char_indices() {
            match character {
                '{' => {
                    if depth == 1 {
                        let selector = body[selector_start..index].trim();
                        assert!(
                            selector.starts_with(":where(") || selector.starts_with("/*"),
                            "a rule outside :where(): {selector}"
                        );
                    }
                    depth += 1;
                }
                '}' => {
                    depth -= 1;
                    if depth == 1 {
                        selector_start = index + 1;
                    }
                }
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        assert_eq!(depth, 0);
        // It covers what an unstyled page shows.
        for needle in [
            ":where(body)",
            ":where(a)",
            "select",
            "textarea",
            "::-webkit-scrollbar",
            "color-scheme",
            "var(--yp-radius-control)",
        ] {
            assert!(sheet.contains(needle), "{needle}");
        }
    }

    #[test]
    fn a_missing_declared_icon_falls_back_to_the_root_pair() {
        let metadata = metadata_of("name = \"Plain\"\n[yappers]\nicon = \"missing/icon.svg\"\n");
        assert_eq!(metadata.icon, None);
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("icon.jpg", b"jpg".as_slice(), None),
            (
                "manifest.toml",
                b"name = \"Plain\"\n[yappers]\nicon = \"missing/icon.svg\"\n".as_slice(),
                None,
            ),
        ]);
        assert_eq!(
            archive.manifest.as_ref().unwrap().metadata.icon.as_deref(),
            Some("icon.jpg")
        );
    }

    #[test]
    fn manifest_text_is_bounded_and_control_free() {
        let long = "a".repeat(MAX_DESCRIPTION_CHARS + 20);
        let manifest = format!(
            "name = \"Plain\"\n[yappers]\ndescription = \"{long}\\u0007\\u202E\"\nauthor = \"{}\"\nhomepage = \"{}\"\ncategories = [\"games\", \"GAMES\", \"not-a-category\"]\n",
            "b".repeat(MAX_AUTHOR_CHARS + 20),
            "h".repeat(MAX_HOMEPAGE_BYTES + 20),
        );
        let metadata = metadata_of(&manifest);
        let description = metadata.description.unwrap();
        assert_eq!(description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(
            description.chars().all(|character| !character.is_control()
                && !matches!(character, '\u{202E}' | '\u{2066}'))
        );
        let author = metadata.author.unwrap();
        assert_eq!(author.chars().count(), MAX_AUTHOR_CHARS);
        assert!(author.len() <= MAX_AUTHOR_BYTES);
        assert_eq!(metadata.homepage, None, "a cut URL is not a homepage");
        assert_eq!(metadata.categories, ["games"]);
    }

    #[test]
    fn only_a_whole_https_homepage_is_kept() {
        let homepage = |value: &str| {
            metadata_of(&format!(
                "name = \"Plain\"\n[yappers]\nhomepage = \"{value}\"\n"
            ))
            .homepage
        };
        assert_eq!(
            homepage("https://yappers.io/yapps/chess").as_deref(),
            Some("https://yappers.io/yapps/chess")
        );
        for refused in [
            "javascript:alert(1)",
            "file:///C:/Windows",
            "http://example.com",
            "https://user:pass@example.com/",
            "not a url",
        ] {
            assert_eq!(homepage(refused), None, "{refused}");
        }
    }

    #[test]
    fn unknown_manifest_keys_are_ignored() {
        let manifest = r#"
name = "Plain"
unknown_root = true

[yappers]
version = "1.2.0"
update_url = "https://yappers.io/yapps/plain.update.json"
auto_update = true
author_key = "ed25519:abc"
future_key = { nested = true }

[yappers.l10n.tr]
name = "Düz"
future = "ignored"

[yappers.unknown]
anything = 1
"#;
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", manifest.as_bytes(), None),
        ]);
        let metadata = &archive.manifest.as_ref().unwrap().metadata;
        assert_eq!(metadata.l10n["tr"].name.as_deref(), Some("Düz"));
        assert_eq!(archive.manifest_name().as_deref(), Some("Plain"));
    }

    #[test]
    fn a_plain_standard_manifest_has_no_metadata() {
        let archive = archive(&[
            ("index.html", b"ok".as_slice(), None),
            (
                "manifest.toml",
                b"name = \"Plain\"\nsource_code_url = \"https://example.org/source\"\n".as_slice(),
                None,
            ),
        ]);
        assert_eq!(archive.manifest_name().as_deref(), Some("Plain"));
        let metadata = &archive.manifest.as_ref().unwrap().metadata;
        assert_eq!(metadata.description, None);
        assert_eq!(metadata.author, None);
        assert_eq!(metadata.homepage, None);
        assert!(metadata.categories.is_empty());
        assert!(metadata.l10n.is_empty());
        assert_eq!(metadata.icon, None);
    }

    #[test]
    fn a_plain_manifest_and_a_broken_one_still_open() {
        let plain = archive(&[
            ("index.html", b"ok".as_slice(), None),
            (
                "manifest.toml",
                b"name = \"Plain\"\nsource_code_url = \"https://example.org\"\n".as_slice(),
                None,
            ),
        ]);
        assert_eq!(plain.manifest_name().as_deref(), Some("Plain"));
        let broken = archive(&[
            ("index.html", b"ok".as_slice(), None),
            ("manifest.toml", b"name = [not toml\n".as_slice(), None),
        ]);
        assert_eq!(broken.manifest_name(), None);
    }
}
