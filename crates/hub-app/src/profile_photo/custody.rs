use super::*;

fn photo_io<T>(operation: &'static str, result: std::io::Result<T>) -> std::io::Result<T> {
    result.inspect_err(|error| log_photo_io(operation, error))
}

fn log_photo_io(operation: &'static str, error: &std::io::Error) {
    tracing::warn!(operation, kind = ?error.kind(), errno = error.raw_os_error(), "profile photo filesystem operation failed");
    #[cfg(target_os = "android")]
    {
        use std::ffi::{CString, c_char, c_int};
        #[link(name = "log")]
        unsafe extern "C" {
            fn __android_log_write(
                priority: c_int,
                tag: *const c_char,
                text: *const c_char,
            ) -> c_int;
        }
        // Only static stage names and public errno/kind values enter logcat.
        let text = format!(
            "category=photo_io operation={operation} io_kind={:?} errno={:?}",
            error.kind(),
            error.raw_os_error()
        );
        let (Ok(tag), Ok(text)) = (CString::new("YappersProfile"), CString::new(text)) else {
            return;
        };
        // SAFETY: android/log.h declares this synchronous string-writing API.
        // Both NUL-terminated CStrings remain alive throughout the call.
        unsafe {
            let _ = __android_log_write(5, tag.as_ptr(), text.as_ptr());
        }
    }
}

/// Android denies publishing these app-data photos with hard links. The
/// existing tempfile implementation uses an atomic rename with NOREPLACE
/// through rustix's maintained syscall binding, including older Android APIs.
/// Failure must retain the synced staging bytes: they are owned user content,
/// not an automatically disposable temporary file.
#[cfg(any(target_os = "android", test))]
pub(super) fn persist_staged_noclobber(
    staging: &std::path::Path,
    destination: &std::path::Path,
) -> std::io::Result<()> {
    let mut staging = tempfile::TempPath::from_path(staging);
    staging.disable_cleanup(true);
    staging
        .persist_noclobber(destination)
        .map_err(|failure| failure.error)
}

#[cfg(test)]
thread_local! {
    pub(super) static CACHE_DELETE_FAILURE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn remove_cache_file(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(test)]
    if CACHE_DELETE_FAILURE.with(|blocked| blocked.borrow().as_deref() == Some(path)) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    std::fs::remove_file(path)
}

/// The folder of `owner`'s photos: named by a keyed hash of the account (ADR 0066), so the
/// folder names do not list the accounts this device keeps photos of.
pub(crate) fn owner_directory(app: &HubApp, owner: AccountId) -> PathBuf {
    app.data_dir()
        .join("profile-photos")
        .join(owner_directory_name(app, owner))
}

fn owner_directory_name(app: &HubApp, owner: AccountId) -> String {
    let key = app
        .store()
        .data_key()
        .subkey(hub_crypto::DataPurpose::Avatars);
    let mut hasher = blake3::Hasher::new_keyed(&key);
    hasher.update(b"profile photo owner folder\0");
    hasher.update(owner.as_bytes());
    hasher.finalize().to_hex().to_string()
}

type OwnerLocks = BTreeMap<PathBuf, std::sync::Weak<std::sync::Mutex<()>>>;
static LOCKS: std::sync::OnceLock<std::sync::Mutex<OwnerLocks>> = std::sync::OnceLock::new();

pub(crate) fn owner_lock(app: &HubApp, owner: AccountId) -> Arc<std::sync::Mutex<()>> {
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    let path = owner_directory(app, owner);
    if let Some(lock) = locks.get(&path).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(std::sync::Mutex::new(()));
    locks.insert(path, Arc::downgrade(&lock));
    lock
}

/// The profile-photo owner locks still held, for `app`'s data directory when
/// given. A swap finds none of its own: every owner that used one has dropped
/// it. Another app's locks (an inactive slot's light runtime) are not counted.
pub(crate) fn process_state_locks(app: Option<&HubApp>) -> usize {
    let Some(locks) = LOCKS.get() else {
        return 0;
    };
    let mut locks = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    match app {
        Some(app) => locks
            .keys()
            .filter(|path| path.starts_with(app.data_dir()))
            .count(),
        None => 0,
    }
}

pub(super) fn mark_owned(app: &HubApp, owner: AccountId) -> Result<(), ProfilePhotoError> {
    let directory = owner_directory(app, owner);
    photo_io(
        "owner_directory_create",
        std::fs::create_dir_all(&directory),
    )?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(".owned"))
    {
        Ok(mut marker) => {
            photo_io(
                "owner_marker_write",
                marker.write_all(b"profile-photo-user-content-v1"),
            )?;
            photo_io("owner_marker_sync", marker.sync_all())?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            log_photo_io("owner_marker_open", &error);
            return Err(error.into());
        }
    }
    Ok(())
}

pub(super) fn is_owned(app: &HubApp, owner: AccountId) -> bool {
    owner_directory(app, owner).join(".owned").is_file()
}

pub(super) fn hex(bytes: &[u8; 32]) -> String {
    blake3::Hash::from(*bytes).to_hex().to_string()
}

/// A photo file's purpose name, bound into its sealing (ADR 0066).
const PHOTO_PURPOSE: &str = "profile-photo";
/// What sealing adds to a photo: the layout tag, the nonce and the tag.
const SEALING_BYTES: u64 = 4 + 24 + 16;

/// The sealer of profile photos: the data folder's avatar key.
fn photo_files(app: &HubApp) -> hub_crypto::data_at_rest::SealedFiles {
    app.store()
        .data_key()
        .sealed_files(hub_crypto::DataPurpose::Avatars)
}

pub(super) fn photo_path(
    app: &HubApp,
    account: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> PathBuf {
    owner_directory(app, account).join(hex(reference.hash.as_bytes()))
}

#[cfg(test)]
thread_local! {
    /// Full photo verifications (BLAKE3 and container header) this thread ran;
    /// the recovery-tick cost tests read it.
    pub(super) static PHOTO_VERIFICATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one full photo verification for the recovery-tick cost tests; nothing outside tests.
fn note_photo_verification() {
    #[cfg(test)]
    PHOTO_VERIFICATIONS.with(|count| count.set(count.get() + 1));
}

pub(super) fn verify(
    reference: &ProfileAvatarBlobRef,
    encoded: &[u8],
) -> Result<(), ProfilePhotoError> {
    note_photo_verification();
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
    let lock = owner_lock(app, account);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .is_some_and(|identity| identity.account_id() == account)
    {
        mark_owned(app, account)?;
    }
    let reference = ProfileAvatarBlobRef {
        hash: ProfilePhotoHash::from_bytes(*blake3::hash(avatar.as_slice()).as_bytes()),
        bytes: avatar.as_slice().len() as u64,
    };
    verify(&reference, avatar.as_slice())?;
    match read_photo(app, account, &reference) {
        Ok(Some(_)) => return Ok(reference),
        Ok(None) | Err(ProfilePhotoError::Invalid) => {}
        Err(error) => {
            if let ProfilePhotoError::Io(io) = &error {
                log_photo_io("photo_existing_read", io);
            }
            return Err(error);
        }
    }
    let path = photo_path(app, account, &reference);
    let directory = path.parent().ok_or(ProfilePhotoError::Invalid)?;
    photo_io("photo_directory_create", std::fs::create_dir_all(directory))?;
    let mut random = [0_u8; 32];
    OsEntropy.fill(&mut random)?;
    let staging_path = directory.join(format!(
        "{}.staging-{}",
        hex(reference.hash.as_bytes()),
        hex(&random)
    ));
    let sealed = photo_files(app)
        .seal(PHOTO_PURPOSE, avatar.as_slice(), &mut OsEntropy)
        .map_err(|_| ProfilePhotoError::Invalid)?;
    let mut staging = photo_io(
        "photo_staging_open",
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging_path),
    )?;
    photo_io("photo_staging_write", staging.write_all(&sealed))?;
    photo_io("photo_staging_sync_before_publish", staging.sync_all())?;
    drop(staging);
    // Publish an exclusive directory entry only after all bytes reached durable storage. On
    // Android an atomic move transfers the same durable bytes into the canonical name;
    // elsewhere a hard link does, and the staging name goes once the photo is published. A
    // collision or any other error keeps the staging file, which the next start publishes or
    // removes ([`clean_staging`]); the destination is never overwritten.
    #[cfg(target_os = "android")]
    let publication = persist_staged_noclobber(&staging_path, &path);
    #[cfg(not(target_os = "android"))]
    let publication = std::fs::hard_link(&staging_path, &path);
    #[cfg(not(target_os = "android"))]
    if publication.as_ref().map_or_else(
        |error| error.kind() == std::io::ErrorKind::AlreadyExists,
        |()| true,
    ) {
        let _ = std::fs::remove_file(&staging_path);
    }
    match publication {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A concurrent writer may have published the same hash. Trust only verified bytes.
            read_photo(app, account, &reference)?.ok_or(ProfilePhotoError::Invalid)?;
        }
        Err(error) => {
            #[cfg(target_os = "android")]
            log_photo_io("photo_publish_noclobber", &error);
            #[cfg(not(target_os = "android"))]
            log_photo_io("photo_publish_hard_link", &error);
            return Err(error.into());
        }
    }
    #[cfg(unix)]
    photo_io(
        "photo_publish_directory_sync",
        photo_io("photo_directory_open", std::fs::File::open(directory))?.sync_all(),
    )?;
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
    read_file(
        &photo_files(app),
        &photo_path(app, account, reference),
        reference,
    )
}

/// The photo sealed at `path`, opened in memory only and verified against `reference`.
fn read_file(
    files: &hub_crypto::data_at_rest::SealedFiles,
    path: &std::path::Path,
    reference: &ProfileAvatarBlobRef,
) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.len() != reference.bytes + SEALING_BYTES {
        return Err(ProfilePhotoError::Invalid);
    }
    let mut sealed = Vec::with_capacity(metadata.len() as usize);
    std::fs::File::open(path)?
        .take(metadata.len() + 1)
        .read_to_end(&mut sealed)?;
    let encoded = files
        .open(PHOTO_PURPOSE, &sealed)
        .map_err(|_| ProfilePhotoError::Invalid)?;
    verify(reference, &encoded)?;
    ProfileSmallAvatar::new(encoded.to_vec())
        .map(Some)
        .map_err(|_| ProfilePhotoError::Invalid)
}

/// At start: every staging file a crash left behind is published when its photo is missing and
/// it opens, and removed otherwise, so no second copy of a photo stays on disk.
pub(crate) fn clean_staging(app: &HubApp) {
    let Ok(owners) = std::fs::read_dir(app.data_dir().join("profile-photos")) else {
        return;
    };
    let files = photo_files(app);
    for owner in owners.flatten() {
        if !owner.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(owner.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((hash, _)) = name.split_once(".staging-") else {
                continue;
            };
            let canonical = owner.path().join(hash);
            let opens = std::fs::read(entry.path())
                .ok()
                .is_some_and(|sealed| files.open(PHOTO_PURPOSE, &sealed).is_ok());
            if opens && !canonical.exists() && std::fs::rename(entry.path(), &canonical).is_ok() {
                continue;
            }
            if let Err(error) = std::fs::remove_file(entry.path())
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log_photo_io("photo_staging_cleanup", &error);
            }
        }
    }
}

/// Product cache retention. Never enters an own-account user-content namespace, nor follows
/// directories/symlinks. Failed cleanup is reported independently of download eligibility.
pub(super) fn prune_friend_directory(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    current: Option<&ProfileAvatarBlobRef>,
) -> bool {
    if owner == local || is_owned(app, owner) {
        return true;
    }
    let lock = owner_lock(app, owner);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    prune_cache_directory(&owner_directory(app, owner), current)
}

pub(super) fn discard_damaged_friend_photo(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> bool {
    if owner == local || is_owned(app, owner) {
        return false;
    }
    let lock = owner_lock(app, owner);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let directory = owner_directory(app, owner);
    let hash = hex(reference.hash.as_bytes());
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    let mut success = true;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name == hash || name.starts_with(&format!("{hash}.staging-")))
            && let Err(error) = remove_cache_file(&entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            success = false;
        }
    }
    success
}

pub(super) fn prune_former_friend_directories(
    app: &HubApp,
    local: AccountId,
    accepted: &std::collections::BTreeSet<AccountId>,
) -> bool {
    let entries = match std::fs::read_dir(app.data_dir().join("profile-photos")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let kept: std::collections::BTreeSet<String> = std::iter::once(local)
        .chain(accepted.iter().copied())
        .map(|owner| owner_directory_name(app, owner))
        .collect();
    let mut success = true;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.len() != 64 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        // A folder named for no current friend is a former friend's cache, unless it holds
        // this device's own photos.
        if kept.contains(&name) || entry.path().join(".owned").is_file() {
            continue;
        }
        success &= prune_cache_directory(&entry.path(), None);
    }
    success
}

/// Removes the cached photos in `directory`, all but `current`'s; the folder goes too when
/// nothing is current. Never follows a folder or a link.
fn prune_cache_directory(
    directory: &std::path::Path,
    current: Option<&ProfileAvatarBlobRef>,
) -> bool {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let hash = current.map(|reference| hex(reference.hash.as_bytes()));
    let mut success = true;
    for entry in entries {
        let Ok(entry) = entry else {
            success = false;
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if hash
            .as_ref()
            .is_some_and(|hash| name == *hash || name.starts_with(&format!("{hash}.staging-")))
        {
            continue;
        }
        if let Err(error) = remove_cache_file(&entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            success = false;
        }
    }
    if current.is_none() {
        let _ = std::fs::remove_dir(directory);
    }
    success
}
