//! Bot packages: a folder holding `yappers-bot.json` and its files, added from GitHub, a zip
//! URL, a local zip or a local folder (`bot add <name> --from <source>`).
//!
//! - **Pinned:** a GitHub source is resolved to its commit sha and fetched as the codeload zip
//!   of exactly that commit; any other source is pinned by its sha256. The pin is saved in the
//!   server config, and `bot update` fetches the same source again.
//! - **Bounded unpacking:** at most [`MAX_ZIP_BYTES`] of zip, [`MAX_FILES`] files and
//!   [`MAX_UNPACKED_BYTES`] unpacked; absolute paths, `..`, and symlinks are refused.
//! - **Asked first:** the manifest is shown (with the plain statement that its code runs with
//!   the server user's rights) and nothing is enabled before a `y` (or `--yes`).
use crate::protocol::{self, SlashCommand};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{BufRead, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub const MANIFEST: &str = "yappers-bot.json";
pub const MAX_ZIP_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_FILES: usize = 2_000;
pub const MAX_UNPACKED_BYTES: u64 = 200 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_PERMISSIONS: usize = 32;
const GITHUB_HOSTS: [&str; 3] = ["github.com", "api.github.com", "codeload.github.com"];
/// The app's permission names; a package asking for another is shown as unknown.
const KNOWN_PERMISSIONS: [&str; 27] = [
    "add_reactions",
    "attach_files",
    "ban",
    "create_threads",
    "delete_others_messages",
    "edit_info",
    "install_app",
    "invite",
    "join_voice",
    "kick",
    "manage_channels",
    "manage_expressions",
    "manage_roles",
    "manage_sounds",
    "manage_space",
    "manage_threads",
    "mirror_space",
    "moderate_members",
    "moderate_messages",
    "pin_messages",
    "send_in_threads",
    "send_message",
    "speak",
    "stream",
    "unban",
    "use_soundboard",
    "view_channel",
];

/// `yappers-bot.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Manifest {
    pub v: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    pub runtime: Runtime,
    pub entry: String,
    #[serde(default)]
    pub commands: Vec<SlashCommand>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub homepage: String,
    /// The events and channels the script wants by default (a runtime `subscribe`
    /// replaces them). Absent means everything the bot can read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<Listen>,
}

/// A manifest's default event filter: channel ids or names, and event names.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Listen {
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Node,
    Python,
}

impl Runtime {
    /// The program that runs an entry file of this runtime.
    pub fn program(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Python if cfg!(windows) => "python",
            Self::Python => "python3",
        }
    }
}

/// Where a package comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    GitHub {
        owner: String,
        repo: String,
        path: String,
        reference: String,
    },
    ZipUrl(String),
    LocalZip(PathBuf),
    LocalDir(PathBuf),
}

fn github_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 100
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && part != "."
        && part != ".."
}

/// A git reference as a source may name it: `/`-separated segments of the characters a
/// GitHub owner or repository may use, none `.` or `..`. It goes into GitHub API paths
/// as it is, so nothing in it may change the path (`..`, `?`, `#`, `%`, a space).
fn github_reference(reference: &str) -> bool {
    !reference.is_empty() && reference.len() <= 200 && reference.split('/').all(github_part)
}

/// Whether `reference` may name a commit by (a prefix of) its sha: GitHub resolves those in
/// the whole fork network, so the commit may come from any fork.
/// Whether a fetched reference's commit must be checked against the default branch before
/// the preview may drop the fork warning: every reference but `HEAD` (the default branch).
fn needs_default_branch_check(reference: &str) -> bool {
    !reference.eq_ignore_ascii_case("HEAD")
}

fn names_a_sha(reference: &str) -> bool {
    reference.len() >= 4
        && reference.len() <= 40
        && reference.bytes().all(|b| b.is_ascii_hexdigit())
}

fn clean_subpath(path: &str) -> Result<String, String> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.iter().all(|p| github_part(p)) {
        Ok(parts.join("/"))
    } else {
        Err(format!("bad path in the source: {path}"))
    }
}

impl Source {
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(rest) = text.strip_prefix("github:") {
            let (location, reference) = rest.split_once('@').unwrap_or((rest, "HEAD"));
            let mut parts = location.splitn(3, '/');
            let (Some(owner), Some(repo)) = (parts.next(), parts.next()) else {
                return Err("github:<owner>/<repo>[/<path>][@<ref>]".into());
            };
            if !github_part(owner) || !github_part(repo) || !github_reference(reference) {
                return Err(format!("bad GitHub source {text}"));
            }
            return Ok(Self::GitHub {
                owner: owner.into(),
                repo: repo.into(),
                path: clean_subpath(parts.next().unwrap_or(""))?,
                reference: reference.into(),
            });
        }
        if text.starts_with("https://") || text.starts_with("http://") {
            let url = url::Url::parse(text).map_err(|e| format!("{text}: {e}"))?;
            if url.scheme() != "https" {
                return Err("only https sources".into());
            }
            if url.host_str() == Some("github.com") {
                let segments: Vec<&str> = url
                    .path_segments()
                    .map(Iterator::collect)
                    .unwrap_or_default();
                // /<owner>/<repo>/tree/<ref>/<path...>
                if let [owner, repo, "tree", reference, path @ ..] = segments.as_slice()
                    && github_part(owner)
                    && github_part(repo)
                    && github_reference(reference)
                {
                    return Ok(Self::GitHub {
                        owner: (*owner).into(),
                        repo: (*repo).into(),
                        path: clean_subpath(&path.join("/"))?,
                        reference: (*reference).into(),
                    });
                }
                if let [owner, repo] = segments.as_slice()
                    && github_part(owner)
                    && github_part(repo)
                {
                    return Ok(Self::GitHub {
                        owner: (*owner).into(),
                        repo: (*repo).into(),
                        path: String::new(),
                        reference: "HEAD".into(),
                    });
                }
            }
            if url.path().ends_with(".zip") {
                return Ok(Self::ZipUrl(text.into()));
            }
            return Err(format!("{text} is neither a GitHub tree link nor a .zip"));
        }
        let path = PathBuf::from(text);
        if path.is_dir() {
            Ok(Self::LocalDir(path))
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            && path.is_file()
        {
            Ok(Self::LocalZip(path))
        } else {
            Err(format!("{text}: no such folder or .zip"))
        }
    }
}

/// A fetched, unpacked and checked package, waiting in `dir` to be accepted.
#[derive(Debug)]
pub struct Fetched {
    pub manifest: Manifest,
    pub pin: String,
    /// A GitHub commit named by its sha: GitHub serves a fork's commit under the repository's
    /// name too, so the preview says it may come from a fork.
    pub commit_from_any_fork: bool,
}

fn client(github: bool) -> Result<reqwest::Client, String> {
    let tls = hub_net::endpoint::web_tls_client_config().map_err(|e| e.to_string())?;
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        let host_ok = attempt.url().scheme() == "https"
            && (!github
                || attempt
                    .url()
                    .host_str()
                    .is_some_and(|h| GITHUB_HOSTS.contains(&h)));
        if attempt.previous().len() >= 5 || !host_ok {
            attempt.stop()
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(policy)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .user_agent("yappers-server")
        .build()
        .map_err(|e| e.to_string())
}

/// Reads at most `limit` bytes of a response; a larger one is refused.
async fn bounded_body(mut response: reqwest::Response, limit: u64) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!("{} answered {}", response.url(), response.status()));
    }
    if response.content_length().is_some_and(|len| len > limit) {
        return Err(format!("the download is over {limit} bytes"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > limit {
            return Err(format!("the download is over {limit} bytes"));
        }
    }
    Ok(body)
}

fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

/// Fetches `source` and unpacks it into `staging` (which must not exist yet).
pub async fn fetch(source: &Source, staging: &Path) -> Result<Fetched, String> {
    match source {
        Source::GitHub {
            owner,
            repo,
            path,
            reference,
        } => {
            let client = client(true)?;
            let named_sha = names_a_sha(reference);
            let sha = if reference.len() == 40 && named_sha {
                reference.to_ascii_lowercase()
            } else {
                let response = client
                    .get(format!(
                        "https://api.github.com/repos/{owner}/{repo}/commits/{reference}"
                    ))
                    .header("Accept", "application/vnd.github.sha")
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let sha = String::from_utf8(bounded_body(response, 128).await?)
                    .map_err(|_| "GitHub answered no commit".to_owned())?;
                let sha = sha.trim().to_ascii_lowercase();
                if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(format!("no commit {reference} in {owner}/{repo}"));
                }
                sha
            };
            let response = client
                .get(format!(
                    "https://codeload.github.com/{owner}/{repo}/zip/{sha}"
                ))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let zip = bounded_body(response, MAX_ZIP_BYTES).await?;
            // The codeload zip holds one top folder, `<repo>-<sha>/`.
            unpack(&zip, staging, Some(path))?;
            // Any reference other than `HEAD` can name a commit from any fork: a sha (whole
            // or a prefix), and also a pull request's `refs/pull/N/head`, which GitHub resolves
            // inside this repository to a commit pushed to someone's fork. Unless GitHub says
            // the default branch contains the commit (one bounded request), the preview says so.
            let checked = needs_default_branch_check(reference);
            let on_default_branch = checked && on_default_branch(&client, owner, repo, &sha).await;
            let mut fetched = finish(staging, sha)?;
            fetched.commit_from_any_fork = checked && !on_default_branch;
            Ok(fetched)
        }
        Source::ZipUrl(url) => {
            let response = client(false)?
                .get(url)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let zip = bounded_body(response, MAX_ZIP_BYTES).await?;
            unpack(&zip, staging, None)?;
            finish(staging, sha256_hex(&zip))
        }
        Source::LocalZip(path) => {
            let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
            if size > MAX_ZIP_BYTES {
                return Err(format!("{} is over {MAX_ZIP_BYTES} bytes", path.display()));
            }
            let zip = std::fs::read(path).map_err(|e| e.to_string())?;
            unpack(&zip, staging, None)?;
            finish(staging, sha256_hex(&zip))
        }
        Source::LocalDir(path) => {
            let pin = copy_dir(path, staging)?;
            finish(staging, pin)
        }
    }
}

/// Whether a GitHub compare of the default branch with a commit (`HEAD...<sha>`) says the
/// branch contains the commit.
fn contained_in_default_branch(compare: &serde_json::Value) -> bool {
    matches!(compare["status"].as_str(), Some("behind" | "identical"))
}

/// Asks GitHub once whether `owner/repo`'s default branch contains `sha`; any failure answers
/// no (the preview then keeps its fork warning).
async fn on_default_branch(client: &reqwest::Client, owner: &str, repo: &str, sha: &str) -> bool {
    let Ok(response) = client
        .get(format!(
            "https://api.github.com/repos/{owner}/{repo}/compare/HEAD...{sha}?per_page=1"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    bounded_body(response, 256 * 1024)
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body).ok())
        .is_some_and(|compare| contained_in_default_branch(&compare))
}

fn finish(staging: &Path, pin: String) -> Result<Fetched, String> {
    let manifest = read_manifest(staging)?;
    Ok(Fetched {
        manifest,
        pin,
        commit_from_any_fork: false,
    })
}

/// A relative path with only normal parts, or why not.
fn safe_relative(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if name.contains('\\') || name.contains(':') {
        return Err(format!("{name}: refused path"));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err(format!("{name}: absolute or parent paths are refused")),
        }
    }
    Ok(clean)
}

/// Unpacks `zip` into `into`, within the bounds. With `subdir`, the zip's single top folder is
/// dropped and only `subdir` inside it is kept (a GitHub codeload zip).
pub fn unpack(zip: &[u8], into: &Path, subdir: Option<&str>) -> Result<(), String> {
    if zip.len() as u64 > MAX_ZIP_BYTES {
        return Err(format!("the zip is over {MAX_ZIP_BYTES} bytes"));
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    if archive.len() > MAX_FILES {
        return Err(format!("the zip holds over {MAX_FILES} entries"));
    }
    std::fs::create_dir_all(into).map_err(|e| e.to_string())?;
    let mut total = 0_u64;
    let mut files = 0_usize;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        if entry.is_symlink() {
            return Err(format!("{name}: symlinks are refused"));
        }
        let relative = safe_relative(&name)?;
        let relative = match subdir {
            None => relative,
            Some(subdir) => {
                let mut parts = relative.components();
                parts.next();
                let inside = parts.as_path();
                let prefix = Path::new(subdir);
                match inside.strip_prefix(prefix) {
                    Ok(rest) if !rest.as_os_str().is_empty() => rest.to_path_buf(),
                    _ => continue,
                }
            }
        };
        let target = into.join(&relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        files += 1;
        if files > MAX_FILES {
            return Err(format!("the package holds over {MAX_FILES} files"));
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&target).map_err(|e| e.to_string())?;
        // Counted as it is written: a header's size is the packer's claim, not a bound.
        let left = MAX_UNPACKED_BYTES - total;
        let written =
            std::io::copy(&mut (&mut entry).take(left + 1), &mut out).map_err(|e| e.to_string())?;
        total += written;
        if total > MAX_UNPACKED_BYTES {
            return Err(format!(
                "the package unpacks to over {MAX_UNPACKED_BYTES} bytes"
            ));
        }
    }
    Ok(())
}

/// Copies a local package folder within the same bounds; answers its content sha256.
fn copy_dir(from: &Path, into: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut files = 0_usize;
    let mut total = 0_u64;
    let mut pending = vec![PathBuf::new()];
    let mut entries = Vec::new();
    while let Some(relative) = pending.pop() {
        let mut children: Vec<_> = std::fs::read_dir(from.join(&relative))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        children.sort_by_key(std::fs::DirEntry::file_name);
        for child in children {
            let path = relative.join(child.file_name());
            let kind = child.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err(format!("{}: symlinks are refused", path.display()));
            }
            if kind.is_dir() {
                if child.file_name() != ".git" && child.file_name() != "node_modules" {
                    pending.push(path);
                }
            } else {
                entries.push(path);
            }
        }
    }
    entries.sort();
    for relative in entries {
        files += 1;
        if files > MAX_FILES {
            return Err(format!("the package holds over {MAX_FILES} files"));
        }
        let bytes = std::fs::read(from.join(&relative)).map_err(|e| e.to_string())?;
        total += bytes.len() as u64;
        if total > MAX_UNPACKED_BYTES {
            return Err(format!("the package is over {MAX_UNPACKED_BYTES} bytes"));
        }
        let name = relative.to_string_lossy().replace('\\', "/");
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        let target = into.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(data_encoding::HEXLOWER.encode(&hasher.finalize()))
}

/// Reads and checks `dir/yappers-bot.json`.
pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|_| format!("the package has no {MANIFEST}"))?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("{MANIFEST} is too large"));
    }
    let mut manifest: Manifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("{MANIFEST}: {e}"))?;
    // What the operator reads (and confirms by hash) carries no invisible characters.
    for field in [
        &mut manifest.description,
        &mut manifest.author,
        &mut manifest.license,
        &mut manifest.homepage,
    ] {
        *field = crate::text::clean(field, 1_000);
    }
    validate(&manifest, dir)?;
    Ok(manifest)
}

pub fn validate(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    if manifest.v != 1 {
        return Err(format!("{MANIFEST}: version {} is not 1", manifest.v));
    }
    if !protocol::valid_name(&manifest.name) {
        return Err(format!("{MANIFEST}: name must be 1-32 of [a-z0-9_-]"));
    }
    for (field, value, max) in [
        ("description", &manifest.description, 300),
        ("author", &manifest.author, 100),
        ("license", &manifest.license, 64),
        ("homepage", &manifest.homepage, 300),
    ] {
        if value.chars().count() > max || value.chars().any(char::is_control) {
            return Err(format!(
                "{MANIFEST}: {field} is too long or holds control characters"
            ));
        }
    }
    let entry = safe_relative(&manifest.entry).map_err(|e| format!("{MANIFEST}: entry {e}"))?;
    if entry.as_os_str().is_empty() || !dir.join(&entry).is_file() {
        return Err(format!(
            "{MANIFEST}: entry {} is not a file in the package",
            manifest.entry
        ));
    }
    protocol::validate_commands(&manifest.commands).map_err(|e| format!("{MANIFEST}: {e}"))?;
    if manifest.permissions.len() > MAX_PERMISSIONS
        || manifest
            .permissions
            .iter()
            .any(|p| !protocol::valid_name(p))
    {
        return Err(format!(
            "{MANIFEST}: permissions must be at most {MAX_PERMISSIONS} names"
        ));
    }
    if let Some(listen) = &manifest.listen {
        if listen.channels.len() > MAX_LISTEN_CHANNELS {
            return Err(format!(
                "{MANIFEST}: listen.channels must be at most {MAX_LISTEN_CHANNELS} entries"
            ));
        }
        if listen.events.len() > MAX_LISTEN_EVENTS {
            return Err(format!(
                "{MANIFEST}: listen.events must be at most {MAX_LISTEN_EVENTS} entries"
            ));
        }
        for channel in &listen.channels {
            if !valid_listen_text(channel) {
                return Err(format!("{MANIFEST}: listen.channels has an invalid entry"));
            }
        }
        for event in &listen.events {
            if protocol::canonical_event(event).is_none() {
                return Err(format!(
                    "{MANIFEST}: listen.events names unknown event {event:?}"
                ));
            }
        }
    }
    Ok(())
}

/// How many channel filters and event filters a manifest may name.
const MAX_LISTEN_CHANNELS: usize = 200;
const MAX_LISTEN_EVENTS: usize = 32;

/// A channel id or name a subscription may name: non-empty, at most 100 bytes and no
/// control characters.
pub fn valid_listen_text(value: &str) -> bool {
    (1..=100).contains(&value.len()) && !value.chars().any(char::is_control)
}

/// What the operator is shown before a package is enabled.
pub fn summary(manifest: &Manifest, source: &str, pin: &str) -> String {
    let mut text = format!(
        "Bot package {name}\n  {description}\n  author:   {author}\n  license:  {license}\n  runtime:  {runtime:?}, entry {entry}\n  source:   {source}\n  pinned:   {pin}\n",
        name = manifest.name,
        description = manifest.description,
        author = manifest.author,
        license = manifest.license,
        runtime = manifest.runtime,
        entry = manifest.entry,
    );
    let permissions: Vec<String> = manifest
        .permissions
        .iter()
        .map(|p| {
            if KNOWN_PERMISSIONS.contains(&p.as_str()) {
                p.clone()
            } else {
                format!("{p} (unknown)")
            }
        })
        .collect();
    text.push_str(&format!(
        "  asks for: {}\n",
        if permissions.is_empty() {
            "nothing".into()
        } else {
            permissions.join(", ")
        }
    ));
    let commands: Vec<String> = manifest
        .commands
        .iter()
        .map(|c| format!("/{}", c.name))
        .collect();
    if !commands.is_empty() {
        text.push_str(&format!("  commands: {}\n", commands.join(" ")));
    }
    text.push_str(
        "The permissions are advisory: give the server's account those roles in each Space.\n\
         Its code runs on this machine with the server user's rights. Only add code you trust.\n",
    );
    text
}

/// What changed between two versions of a package: permissions and commands.
pub fn diff(old: &Manifest, new: &Manifest) -> String {
    let mut lines = Vec::new();
    let old_p: BTreeSet<&String> = old.permissions.iter().collect();
    let new_p: BTreeSet<&String> = new.permissions.iter().collect();
    for added in new_p.difference(&old_p) {
        lines.push(format!("  + permission {added}"));
    }
    for removed in old_p.difference(&new_p) {
        lines.push(format!("  - permission {removed}"));
    }
    for command in &new.commands {
        match old.commands.iter().find(|c| c.name == command.name) {
            None => lines.push(format!("  + command /{}", command.name)),
            Some(before) if before != command => {
                lines.push(format!("  ~ command /{}", command.name))
            }
            Some(_) => {}
        }
    }
    for command in &old.commands {
        if !new.commands.iter().any(|c| c.name == command.name) {
            lines.push(format!("  - command /{}", command.name));
        }
    }
    if old.runtime != new.runtime || old.entry != new.entry {
        lines.push(format!(
            "  ~ runs {:?} {} (was {:?} {})",
            new.runtime, new.entry, old.runtime, old.entry
        ));
    }
    if lines.is_empty() {
        "  no change in permissions or commands\n".into()
    } else {
        lines.join("\n") + "\n"
    }
}

/// Shows `text` and asks y/N; `yes` answers for the operator. No answer is a no.
pub fn confirm(text: &str, yes: bool, input: &mut dyn BufRead, output: &mut dyn Write) -> bool {
    let _ = output.write_all(text.as_bytes());
    if yes {
        let _ = writeln!(output, "Enabled (--yes).");
        return true;
    }
    let _ = write!(output, "Enable it? [y/N] ");
    let _ = output.flush();
    let mut answer = String::new();
    if input.read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim(), "y" | "Y" | "yes" | "YES" | "Yes")
}

/// Moves an accepted package from `staging` to `target`, replacing what was there.
pub fn install(staging: &Path, target: &Path) -> Result<(), String> {
    let old = target.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    if target.exists() {
        std::fs::rename(target, &old).map_err(|e| e.to_string())?;
    }
    if let Err(error) = std::fs::rename(staging, target) {
        let _ = std::fs::rename(&old, target);
        return Err(error.to_string());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn manifest_json(name: &str, permissions: &[&str], commands: serde_json::Value) -> String {
        serde_json::json!({"v":1,"name":name,"description":"Echoes","author":"Ada","license":"MIT",
            "runtime":"node","entry":"bot.mjs","commands":commands,"permissions":permissions})
        .to_string()
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn package_zip(prefix: &str) -> Vec<u8> {
        let manifest = manifest_json(
            "echo",
            &["send_message"],
            serde_json::json!([{"name":"echo"}]),
        );
        build_zip(&[
            (&format!("{prefix}{MANIFEST}"), manifest.as_bytes()),
            (&format!("{prefix}bot.mjs"), b"console.log(1)"),
        ])
    }

    #[test]
    fn sources_parse() {
        assert_eq!(
            Source::parse("github:yappers/bots/examples/echo@v1").unwrap(),
            Source::GitHub {
                owner: "yappers".into(),
                repo: "bots".into(),
                path: "examples/echo".into(),
                reference: "v1".into()
            }
        );
        assert_eq!(
            Source::parse("https://github.com/o/r/tree/main/bots/examples/dice").unwrap(),
            Source::GitHub {
                owner: "o".into(),
                repo: "r".into(),
                path: "bots/examples/dice".into(),
                reference: "main".into()
            }
        );
        assert!(matches!(
            Source::parse("https://example.com/b.zip").unwrap(),
            Source::ZipUrl(_)
        ));
        assert!(Source::parse("http://example.com/b.zip").is_err());
        assert!(Source::parse("github:o/../x").is_err());
        assert!(Source::parse("github:o/r/../../etc").is_err());
        assert!(Source::parse("https://example.com/page").is_err());
    }

    /// A reference goes into GitHub API paths as it is: nothing in it may move the path to
    /// another repository or add a query.
    #[test]
    fn a_reference_cannot_change_the_api_path() {
        for bad in [
            "github:org/repo@../../../evil/repo/commits/main",
            "github:org/repo@deadbeef?x=1",
            "github:org/repo@main#frag",
            "github:org/repo@ma%2e%2ein",
            "github:org/repo@feature//x",
            "github:org/repo@a b",
            "https://github.com/org/repo/tree/..%2F..%2Fevil/x",
        ] {
            assert!(Source::parse(bad).is_err(), "{bad} parsed");
        }
        assert!(Source::parse("github:org/repo@feature/new-ui").is_ok());
        assert!(Source::parse("github:org/repo@v1.2.3").is_ok());
    }

    /// A pull request ref resolves inside the trusted repository to a commit from a fork, so it
    /// keeps the default-branch check (and the warning) like a sha does.
    #[test]
    fn a_pull_request_ref_keeps_the_fork_check() {
        assert!(Source::parse("github:org/repo@refs/pull/7/head").is_ok());
        assert!(needs_default_branch_check("refs/pull/7/head"));
        assert!(needs_default_branch_check("pull/7/merge"));
        assert!(needs_default_branch_check("main"));
        assert!(needs_default_branch_check("deadbeef"));
        assert!(!needs_default_branch_check("HEAD"));
    }

    /// GitHub resolves a sha prefix across the fork network as it does a whole sha, so either
    /// keeps the fork warning unless the default branch holds the commit.
    #[test]
    fn a_sha_prefix_counts_as_a_sha() {
        assert!(names_a_sha("deadbeef"));
        assert!(names_a_sha(&"a".repeat(40)));
        assert!(!names_a_sha("main"));
        assert!(!names_a_sha("v1"));
        assert!(!names_a_sha(&"a".repeat(41)));
    }

    #[tokio::test]
    async fn a_local_zip_unpacks_validates_and_is_pinned_by_its_sha256() {
        let root = tempfile::tempdir().unwrap();
        let zip = package_zip("");
        let file = root.path().join("echo.zip");
        std::fs::write(&file, &zip).unwrap();
        let source = Source::parse(&file.display().to_string()).unwrap();
        let fetched = fetch(&source, &root.path().join("staging")).await.unwrap();
        assert_eq!(fetched.pin, sha256_hex(&zip));
        assert_eq!(fetched.manifest.name, "echo");
        assert!(root.path().join("staging/bot.mjs").is_file());
    }

    #[tokio::test]
    async fn a_local_folder_is_pinned_by_its_content() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pkg");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST),
            manifest_json("echo", &[], serde_json::json!([])),
        )
        .unwrap();
        std::fs::write(dir.join("bot.mjs"), "x").unwrap();
        let source = Source::LocalDir(dir.clone());
        let first = fetch(&source, &root.path().join("a")).await.unwrap();
        let again = fetch(&source, &root.path().join("b")).await.unwrap();
        assert_eq!(first.pin, again.pin);
        std::fs::write(dir.join("bot.mjs"), "y").unwrap();
        let changed = fetch(&source, &root.path().join("c")).await.unwrap();
        assert_ne!(first.pin, changed.pin);
    }

    #[test]
    fn zip_slip_absolute_paths_and_symlinks_are_refused() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "../evil.txt",
            "a/../../evil.txt",
            "/etc/evil",
            "C:/evil",
            "a\\..\\evil",
        ] {
            let zip = build_zip(&[(name, b"x")]);
            assert!(
                unpack(&zip, &root.path().join("out"), None).is_err(),
                "{name} was unpacked"
            );
        }
        assert!(!root.path().join("evil.txt").exists());
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .add_symlink("link", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        let zip = writer.finish().unwrap().into_inner();
        assert!(
            unpack(&zip, &root.path().join("sym"), None)
                .unwrap_err()
                .contains("symlink")
        );
    }

    #[test]
    fn the_bounds_hold() {
        let root = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..=MAX_FILES).map(|i| format!("f{i}")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        assert!(unpack(&build_zip(&entries), &root.path().join("many"), None).is_err());
        // A highly compressible bomb stops at the unpacked bound, whatever its header says.
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(true);
        writer.start_file("bomb", options).unwrap();
        let block = vec![0_u8; 1024 * 1024];
        for _ in 0..=(MAX_UNPACKED_BYTES / block.len() as u64) {
            writer.write_all(&block).unwrap();
        }
        let bomb = writer.finish().unwrap().into_inner();
        assert!(bomb.len() < 2 * 1024 * 1024);
        assert!(
            unpack(&bomb, &root.path().join("bomb"), None)
                .unwrap_err()
                .contains("over")
        );
        let oversized = vec![0_u8; usize::try_from(MAX_ZIP_BYTES).unwrap() + 1];
        assert!(unpack(&oversized, &root.path().join("big"), None).is_err());
    }

    #[test]
    fn a_codeload_zip_keeps_only_the_named_subfolder() {
        let root = tempfile::tempdir().unwrap();
        let manifest = manifest_json("dice", &[], serde_json::json!([]));
        let zip = build_zip(&[
            ("repo-abc/README.md", b"top"),
            (
                "repo-abc/bots/examples/dice/yappers-bot.json",
                manifest.as_bytes(),
            ),
            ("repo-abc/bots/examples/dice/bot.mjs", b"x"),
            ("repo-abc/bots/examples/echo/bot.mjs", b"y"),
        ]);
        let out = root.path().join("dice");
        unpack(&zip, &out, Some("bots/examples/dice")).unwrap();
        assert!(out.join("bot.mjs").is_file());
        assert!(!out.join("README.md").exists());
        assert!(read_manifest(&out).is_ok());
    }

    /// `bot add --from github:.../bots/examples/<name>` installs each of these.
    #[test]
    fn the_repository_examples_are_valid_packages() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bots/examples");
        for name in ["echo", "dice", "welcome", "poll-lite"] {
            let manifest = read_manifest(&examples.join(name)).unwrap();
            assert_eq!(manifest.name, name);
            assert!(
                manifest
                    .permissions
                    .iter()
                    .all(|p| KNOWN_PERMISSIONS.contains(&p.as_str()))
            );
        }
    }

    #[test]
    fn manifests_are_validated() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        std::fs::write(dir.join("bot.mjs"), "x").unwrap();
        let write = |text: String| std::fs::write(dir.join(MANIFEST), text).unwrap();
        write(manifest_json(
            "echo",
            &["send_message"],
            serde_json::json!([]),
        ));
        assert!(read_manifest(dir).is_ok());
        write(manifest_json("Echo Bot", &[], serde_json::json!([])));
        assert!(read_manifest(dir).is_err());
        write(manifest_json(
            "echo",
            &["Send Messages"],
            serde_json::json!([]),
        ));
        assert!(read_manifest(dir).is_err());
        write(manifest_json(
            "echo",
            &[],
            serde_json::json!([{"name":"x"},{"name":"x"}]),
        ));
        assert!(read_manifest(dir).is_err());
        write(manifest_json("echo", &[], serde_json::json!([])).replace("bot.mjs", "../bot.mjs"));
        assert!(read_manifest(dir).is_err());
        write(manifest_json("echo", &[], serde_json::json!([])).replace("bot.mjs", "missing.mjs"));
        assert!(read_manifest(dir).is_err());
        write(manifest_json("echo", &[], serde_json::json!([])).replace("\"v\":1", "\"v\":2"));
        assert!(read_manifest(dir).is_err());
        write("{".into());
        assert!(read_manifest(dir).is_err());
    }

    #[test]
    fn the_operator_is_asked_and_yes_skips_the_question() {
        let manifest: Manifest = serde_json::from_str(&manifest_json(
            "echo",
            &["send_message", "send_messages"],
            serde_json::json!([{"name":"echo"}]),
        ))
        .unwrap();
        let text = summary(&manifest, "github:o/r", "abc123");
        assert!(text.contains("send_messages (unknown)"));
        assert!(text.contains("abc123"));
        assert!(text.contains("server user's rights"));
        let mut shown = Vec::new();
        assert!(confirm(
            &text,
            true,
            &mut std::io::Cursor::new(b""),
            &mut shown
        ));
        assert!(confirm(
            &text,
            false,
            &mut std::io::Cursor::new(b"y\n"),
            &mut Vec::new()
        ));
        assert!(!confirm(
            &text,
            false,
            &mut std::io::Cursor::new(b"\n"),
            &mut Vec::new()
        ));
        assert!(!confirm(
            &text,
            false,
            &mut std::io::Cursor::new(b""),
            &mut Vec::new()
        ));
        assert!(!confirm(
            &text,
            false,
            &mut std::io::Cursor::new(b"nope\n"),
            &mut Vec::new()
        ));
    }

    #[test]
    fn an_update_shows_its_permission_and_command_changes() {
        let old: Manifest = serde_json::from_str(&manifest_json(
            "echo",
            &["send_message"],
            serde_json::json!([{"name":"echo"},{"name":"old"}]),
        ))
        .unwrap();
        let new: Manifest = serde_json::from_str(&manifest_json(
            "echo",
            &["send_message", "kick"],
            serde_json::json!([{"name":"echo","description":"changed"},{"name":"roll"}]),
        ))
        .unwrap();
        let text = diff(&old, &new);
        assert!(text.contains("+ permission kick"));
        assert!(text.contains("~ command /echo"));
        assert!(text.contains("+ command /roll"));
        assert!(text.contains("- command /old"));
        assert!(diff(&old, &old).contains("no change"));
    }

    #[test]
    fn install_replaces_the_previous_package() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("echo");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("old"), "1").unwrap();
        let staging = root.path().join(".staging-echo");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("new"), "2").unwrap();
        install(&staging, &target).unwrap();
        assert!(target.join("new").is_file());
        assert!(!target.join("old").exists());
        assert!(!staging.exists());
    }

    /// L8: a manifest's text fields carry no bidi or format characters into the preview.
    #[test]
    fn manifest_text_is_shown_without_invisible_characters() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bot.mjs"), "").unwrap();
        std::fs::write(
            dir.path().join(MANIFEST),
            serde_json::json!({"v":1,"name":"echo","runtime":"node","entry":"bot.mjs",
                "author":"Ada\u{202E}evil\u{2066}","description":"hi\u{200B}there\u{7}"})
            .to_string(),
        )
        .unwrap();
        let manifest = read_manifest(dir.path()).unwrap();
        assert_eq!(manifest.author, "Adaevil");
        assert_eq!(manifest.description, "hithere");
    }

    /// L9: a pinned sha counts as the repository's own only when its default branch contains
    /// it; anything else keeps the fork warning.
    #[test]
    fn a_pinned_commit_on_the_default_branch_loses_the_fork_warning() {
        for (status, contained) in [
            ("behind", true),
            ("identical", true),
            ("ahead", false),
            ("diverged", false),
        ] {
            let compare = serde_json::json!({ "status": status });
            assert_eq!(contained_in_default_branch(&compare), contained, "{status}");
        }
        assert!(!contained_in_default_branch(&serde_json::json!({})));
    }

    #[test]
    fn a_manifest_listen_names_known_events_and_plain_channels() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bot.mjs"), "").unwrap();
        let with = |listen: serde_json::Value| {
            std::fs::write(
                dir.path().join(MANIFEST),
                serde_json::json!({"v":1,"name":"echo","runtime":"node","entry":"bot.mjs",
                    "listen":listen})
                .to_string(),
            )
            .unwrap();
            read_manifest(dir.path())
        };
        assert!(
            with(serde_json::json!({"channels":["general"],"events":["message","poll_closed"]}))
                .is_ok()
        );
        assert!(with(serde_json::json!({"events":["no_such_event"]})).is_err());
        assert!(with(serde_json::json!({"channels":["bad\nname"]})).is_err());
        assert!(with(serde_json::json!({"channels":["x".repeat(101)]})).is_err());
    }
}
