//! Private 0.0.3 profile gate. Use one distinct, password-protected TEST identity per
//! incompatible state and seed it through the old client. Close it and stage a private
//! copy outside the checkout. Put a TEST-0.0.3 file containing "disposable fixture" (one
//! line) in that copy. Use "G0-disposable-profile" as its test-only vault password.
//! For a headless seed, use the same password to seal the folder's data key.
//! For a desktop seed, run both builds with access to the TEST keystore credential.
//!
//! Record the baseline in the release seeding harness while the TEST account is open.
//! Preserve that baseline outside the profile. The candidate's ignored test validates
//! the two input paths and opens only an independent, private scratch copy.
//! The separate `fixture_validator_populated_profiles` test can seed an empty,
//! mode-700 `pkg-G0-fixture` directory via `HUB_003_SEED_DIR` on release e7ef0c183.
//! When compiling that test against the release, record an empty found-copy collection,
//! since the release does not yet expose that repository.

use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use hub_app::HubApp;
use hub_core::{
    account_backup::AccountBackupVersion,
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    receipt::ReceiptUnsigned,
    wire::{PacketKind, ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, SealedOutboxPayload, VaultPassword, VaultRecordKind,
    account_backup::verify_account_backup, open_local_message_body, open_outbox_payload,
    verify_receipt_for_manifest, verify_root_governance,
};
use hub_store::{
    PendingSendOwner, PendingSendState, VaultKey, mailbox::receipt_intent::ReceiptPreference,
};
use serde::{Deserialize, Serialize};

#[path = "../src/friend_test_support/setup.rs"]
#[allow(
    dead_code,
    reason = "shared signed fixture controls also used by other test targets"
)]
mod friend_setup;
#[path = "support/request_admission.rs"]
mod request_admission;

type Check<T> = Result<T, &'static str>;
type Hash = [u8; 32];

const MARKER: &str = "TEST-0.0.3";
const TEST_PASSWORD: &str = "G0-disposable-profile";
const PAGE: usize = 100;
const TEST_DRAFT: &str = "TEST unsent composer draft";
const BACKUP_SETTINGS: &str = "backup-settings.json";
const BACKUP_PREFERENCES: &str = "backup-preferences.json";
const BACKUP_ANCHOR: &str = "restore-backup-anchor.bin";

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Records {
    owner: AccountId,
    device: DeviceId,
    generation: u32,
    manifest: ManifestId,
    manifest_generation: u32,
    dm: RecordDigest,
    contacts: RecordDigest,
    selected_backups: Vec<SelectedBackup>,
    found_backups: Vec<Backup>,
    held_backups: Vec<HeldSlots>,
    pending_sends: RecordDigest,
    pending_deliveries: RecordDigest,
    spaces: RecordDigest,
    read_receipts_enabled: bool,
    chat_lock_entry_hidden: bool,
    chat_lock_has_code: bool,
    backup_reservations: u64,
    backup_floors: BackupFloors,
    backup_documents: BackupDocuments,
    queue_clock_ms: u64,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RecordDigest {
    count: u64,
    digest: Hash,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Backup {
    version: AccountBackupVersion,
    ciphertext: Hash,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct BackupFloors {
    signed: Option<Backup>,
    adopted: Option<AccountBackupVersion>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct BackupDocuments {
    settings: Option<BackupSettings>,
    preferences: Option<Hash>,
    anchor: Option<AccountBackupVersion>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct BackupSettings {
    protect_trusted_friends: bool,
}

#[derive(Deserialize)]
struct SettingsDocument<T> {
    version: u16,
    value: T,
}

/// The version-1 direct-send shape used by the desktop composer fixture.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureDirectIntent {
    v: u8,
    kind: FixtureSendKind,
    peer_account_id: String,
    text: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum FixtureSendKind {
    Direct,
}

fn direct_intent(bytes: &[u8]) -> Check<(AccountId, Hash)> {
    let intent: FixtureDirectIntent =
        serde_json::from_slice(bytes).map_err(|_| "pending composer intent is unreadable")?;
    if intent.v != 1 || intent.text.is_empty() {
        return Err("pending composer intent cannot hydrate");
    }
    let peer = data_encoding::HEXLOWER
        .decode(intent.peer_account_id.as_bytes())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .map(AccountId::from_bytes)
        .ok_or("pending composer intent has an invalid peer")?;
    Ok((peer, *blake3::hash(intent.text.as_bytes()).as_bytes()))
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SelectedBackup {
    backup: Backup,
    chosen: bool,
    begun: bool,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct HeldSlots {
    owner: AccountId,
    chained: Option<Backup>,
    other: Option<Backup>,
}

fn validate_fixture(fixture: &Path, expected: &Path) -> Check<Records> {
    let fixture = require_fixture(fixture)?;
    let expected = plain_path(expected, false, "baseline is missing or unsafe")?;
    if expected.starts_with(fixture) {
        return Err("baseline must be kept independently of the fixture");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if expected
            .metadata()
            .map_err(|_| "cannot check baseline permissions")?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err("baseline must be private to its owner");
        }
    }
    let bytes = fs::read(expected).map_err(|_| "baseline is unreadable")?;
    serde_json::from_slice(&bytes).map_err(|_| "baseline is missing a required logical record")
}

fn plain_path(path: &Path, directory: bool, problem: &'static str) -> Check<PathBuf> {
    let metadata = fs::symlink_metadata(path).map_err(|_| problem)?;
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(problem);
    }
    let resolved = path.canonicalize().map_err(|_| problem)?;
    if resolved
        .ancestors()
        .any(|parent| parent.join(".git").exists())
    {
        return Err("fixture and baseline must be outside the checkout");
    }
    Ok(resolved)
}

fn require_fixture(path: &Path) -> Check<PathBuf> {
    let directory = plain_path(path, true, "fixture is missing")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if directory
            .metadata()
            .map_err(|_| "cannot check fixture permissions")?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err("fixture must be private to its owner");
        }
    }
    let marker = plain_path(
        &directory.join(MARKER),
        false,
        "fixture needs a TEST-0.0.3 marker",
    )?;
    if fs::read_to_string(marker)
        .map_err(|_| "fixture marker is unreadable")?
        .trim()
        != "disposable fixture"
    {
        return Err("fixture needs a TEST-0.0.3 marker");
    }
    Ok(directory)
}

fn copy_fixture(source: &Path, destination: &Path) -> Check<()> {
    let lock = plain_path(
        &source.join(".hub.lock"),
        false,
        "fixture instance lock is missing or unsafe",
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
        .map_err(|_| "cannot open fixture instance lock")?;
    lock.try_lock()
        .map_err(|_| "fixture is in use or cannot be locked")?;
    for required in [
        "hub.redb",
        "identity.current",
        hub_store::data_key::DATA_KEY_FILE,
    ] {
        copy_file(source, destination, required)?;
    }
    for optional in [
        "queue-clock",
        "time-floor",
        BACKUP_SETTINGS,
        BACKUP_PREFERENCES,
        BACKUP_ANCHOR,
    ] {
        if file_is_present(&source.join(optional))? {
            copy_file(source, destination, optional)?;
        }
    }
    let vault = plain_path(
        &source.join("vault"),
        true,
        "fixture vault directory is missing",
    )?;
    let target_vault = destination.join("vault");
    private_directory(&target_vault).map_err(|_| "cannot make scratch vault directory")?;
    for item in fs::read_dir(&vault).map_err(|_| "fixture vault directory is unreadable")? {
        let item = item.map_err(|_| "fixture vault entry is unreadable")?;
        let Some(name) = item.file_name().into_string().ok() else {
            continue;
        };
        if let Some((owner, kind)) = name.split_once('.')
            && owner.len() == 64
            && owner.bytes().all(|byte| byte.is_ascii_hexdigit())
            && matches!(kind, "root.vault" | "device.vault" | "data-key.vault")
        {
            copy_file(&vault, &target_vault, &name)?;
        }
    }
    Ok(())
}

fn file_is_present(path: &Path) -> Check<bool> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err("fixture entry is not a regular file"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("cannot inspect fixture file"),
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)
}

fn private_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn scratch_directory(root: &Path) -> Check<tempfile::TempDir> {
    let root = plain_path(root, true, "scratch root is missing or unsafe")?;
    let builder = tempfile::Builder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::PermissionsExt;
        let mut builder = builder;
        builder.permissions(fs::Permissions::from_mode(0o700));
        builder
    };
    builder
        .tempdir_in(root)
        .map_err(|_| "cannot create private scratch directory")
}

fn copy_file(source: &Path, destination: &Path, name: &str) -> Check<()> {
    let input = plain_path(
        &source.join(name),
        false,
        "fixture file is missing or unsafe",
    )?;
    let mut input = fs::File::open(input).map_err(|_| "fixture file is unreadable")?;
    // create_new makes a new inode even when the supplied fixture itself used hard links.
    let mut output = private_file(&destination.join(name))
        .map_err(|_| "cannot create an independent scratch file")?;
    io::copy(&mut input, &mut output).map_err(|_| "cannot copy fixture file")?;
    Ok(())
}

fn read_document<T>(
    directory: &Path,
    name: &str,
    decode: impl FnOnce(&[u8]) -> Check<T>,
) -> Check<Option<T>> {
    if !file_is_present(&directory.join(name))? {
        return Ok(None);
    }
    let bytes = hub_store::data_key::read_document(directory, name)
        .ok_or("sealed backup document did not open")?;
    decode(&bytes).map(Some)
}

fn decode_settings<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Check<T> {
    let document: SettingsDocument<T> =
        serde_json::from_slice(bytes).map_err(|_| "backup settings document is invalid")?;
    if document.version != 1 {
        return Err("unsupported backup settings document version");
    }
    Ok(document.value)
}

fn backup_documents(directory: &Path) -> Check<BackupDocuments> {
    Ok(BackupDocuments {
        settings: read_document(directory, BACKUP_SETTINGS, decode_settings)?,
        preferences: read_document(directory, BACKUP_PREFERENCES, |bytes| {
            let value = decode_settings::<serde_json::Value>(bytes)?;
            let canonical =
                serde_json::to_vec(&value).map_err(|_| "cannot encode backup preferences")?;
            Ok(*blake3::hash(&canonical).as_bytes())
        })?,
        anchor: read_document(directory, BACKUP_ANCHOR, |bytes| {
            postcard::from_bytes(bytes).map_err(|_| "backup anchor is invalid")
        })?,
    })
}

fn payload_digest(
    device: &DeviceKeyBundle,
    owner: AccountId,
    delivery: DeliveryId,
    sealed: &[u8],
) -> Check<Hash> {
    Ok(*blake3::hash(&open_payload(device, owner, delivery, sealed)?).as_bytes())
}

fn open_payload(
    device: &DeviceKeyBundle,
    owner: AccountId,
    delivery: DeliveryId,
    sealed: &[u8],
) -> Check<Vec<u8>> {
    let sealed =
        SealedOutboxPayload::decode(sealed).map_err(|_| "pending payload seal is invalid")?;
    open_outbox_payload(device, owner, delivery, &sealed)
        .map_err(|_| "pending payload did not open for the expected device")
}

fn open_fixture(directory: &Path) -> Check<Arc<HubApp>> {
    let record = hub_store::data_key::read_data_key_record(directory)
        .ok_or("fixture data-key vault is missing or unreadable")?;
    if record.protector_kind() == hub_crypto::VaultProtectorKind::PasswordArgon2id {
        hub_store::data_key::unlock_or_create_with_password(
            directory,
            &VaultPassword::new(TEST_PASSWORD),
        )
        .map_err(|_| "fixture data-key vault did not unlock")?;
    }
    HubApp::open(Some(directory))
        .map(Arc::new)
        .map_err(|_| "fixture startup failed")
}

fn add_record<T: Serialize>(hasher: &mut blake3::Hasher, value: &T) -> Check<()> {
    let encoded = serde_json::to_vec(value).map_err(|_| "cannot encode fixture evidence")?;
    hasher.update(&(encoded.len() as u64).to_le_bytes());
    hasher.update(&encoded);
    Ok(())
}

fn backup(owner: AccountId, bytes: &[u8], expected: Hash) -> Check<Backup> {
    let verified = verify_account_backup(bytes, owner).map_err(|_| "backup signature failed")?;
    let signed = &verified.envelope().unsigned;
    if signed.ciphertext_hash != expected {
        return Err("backup hash disagrees with its signed file");
    }
    Ok(Backup {
        version: signed.metadata.backup_version,
        ciphertext: signed.ciphertext_hash,
    })
}

fn held_backup(owner: AccountId, meta: &hub_store::HeldBackupMeta, bytes: &[u8]) -> Check<Backup> {
    let signed = backup(owner, bytes, meta.ciphertext_hash)?;
    if signed.version != meta.backup_version {
        return Err("held backup metadata version disagrees with its signed file");
    }
    Ok(signed)
}

fn dm_records(
    store: &hub_store::Store,
    owner: AccountId,
    device: &DeviceKeyBundle,
) -> Check<RecordDigest> {
    let mut hasher = blake3::Hasher::new();
    let mut count = 0;
    let mut cursor = None;
    loop {
        let (messages, next) = store
            .message_archive()
            .scan_account_page(owner, cursor, PAGE)
            .map_err(|_| "cannot read DM archive")?;
        for message in messages {
            let binding = message
                .binding(device)
                .map_err(|_| "DM owner binding changed")?;
            let plaintext = open_local_message_body(device, &binding, message.sealed())
                .map_err(|_| "archived DM did not decrypt")?;
            add_record(
                &mut hasher,
                &(
                    message.peer_account_id(),
                    message.delivery_id(),
                    message.created_at_ms(),
                    message.reply_to(),
                    message.is_friend_copy(),
                    *blake3::hash(&plaintext).as_bytes(),
                ),
            )?;
            count += 1;
        }
        let Some(next) = next else { break };
        cursor = Some(next);
    }
    Ok(RecordDigest {
        count,
        digest: *hasher.finalize().as_bytes(),
    })
}

fn capture(app: &Arc<HubApp>) -> Check<Records> {
    let store = app.store();
    let identity = app
        .activate_local_account()
        .map_err(|_| "local account failed to activate")?
        .ok_or("fixture is missing its local identity")?;
    let owner = identity.account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let password = VaultPassword::new(TEST_PASSWORD);
    let unlocked = app
        .unlock_local_device_password(&password, now)
        .map_err(|_| "device vault failed to unlock with the fixture password")?;
    let device = unlocked.signing_device();
    let root = store
        .vault()
        .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, now)
        .map_err(|_| "root vault failed to unlock with the fixture password")?;
    let challenge = root
        .root()
        .authorize_device(
            device,
            identity.iroh_endpoint_id(),
            GovernanceRefs::new(vec![]).map_err(|_| "invalid signing challenge")?,
            0,
        )
        .map_err(|_| "root vault failed to sign")?;
    verify_root_governance(owner, &challenge).map_err(|_| "root signature failed")?;

    let authority = app
        .current_manifest_authority(owner)
        .map_err(|_| "current manifest evidence is unavailable")?;
    let manifest = authority.manifest();
    let receipt = device
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: DeliveryId::from_bytes([3; DeliveryId::BYTE_LEN]),
            delivery_revision: 0,
            packet_id: PacketId::from_bytes([4; PacketId::BYTE_LEN]),
            sender_account: AccountId::from_bytes([5; AccountId::BYTE_LEN]),
            receiver_account: owner,
            receiving_device: identity.device_id(),
            receiving_device_generation: identity.device_generation(),
            recipient_manifest_id: manifest.manifest_id,
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 1,
            ext: Default::default(),
        })
        .map_err(|_| "device failed to sign")?;
    verify_receipt_for_manifest(&receipt, manifest).map_err(|_| "device signature failed")?;

    let views = store.account_views();
    let view = views
        .current_view(owner)
        .map_err(|_| "cannot read account view")?
        .ok_or("current account view is missing")?;
    let mut contacts = blake3::Hasher::new();
    for (peer, row) in view.peers() {
        add_record(
            &mut contacts,
            &(
                peer,
                row.row_hash,
                views
                    .accepted_contact_since_published(owner, *peer)
                    .map_err(|_| "cannot read contact cutoff evidence")?,
            ),
        )?;
    }
    let mut spaces = blake3::Hasher::new();
    let memberships = app
        .scoped_rooms()
        .list_spaces()
        .map_err(|_| "cannot read Space membership")?;
    for entry in &memberships {
        add_record(
            &mut spaces,
            &(
                entry.room_id,
                entry.owner_account_id,
                entry.is_member,
                entry.is_owner,
                entry.is_admin,
            ),
        )?;
    }

    let mut selected_backups = Vec::new();
    if let Some(selected) = store
        .account_backup_adoptions()
        .pending(owner)
        .map_err(|_| "cannot read selected backup")?
    {
        selected_backups.push(SelectedBackup {
            backup: backup(owner, selected.blob(), selected.ciphertext_hash)?,
            chosen: selected.chosen(),
            begun: selected.begun(),
        });
    }
    let found_backups = store
        .found_restore_copies()
        .map_err(|_| "cannot read found backups")?
        .into_iter()
        .map(|(hash, bytes)| backup(owner, &bytes, hash))
        .collect::<Check<_>>()?;
    let buddies = store.backup_buddies();
    let held = buddies
        .held_copies()
        .map_err(|_| "cannot list held backups")?;
    let held_owners = view
        .peers()
        .keys()
        .copied()
        .chain(std::iter::once(owner))
        .chain(held.into_iter().map(|held| held.owner));
    let mut held_backups = Vec::new();
    let mut visited = HashSet::new();
    for owner in held_owners.filter(|owner| visited.insert(*owner)) {
        let held = buddies
            .held_files(owner)
            .map_err(|_| "cannot read held backup slots")?;
        let read_slot =
            |(meta, bytes): (hub_store::HeldBackupMeta, Vec<u8>)| held_backup(owner, &meta, &bytes);
        let chained = held.chained.map(read_slot).transpose()?;
        let other = held.other.map(read_slot).transpose()?;
        if chained.is_some() || other.is_some() {
            held_backups.push(HeldSlots {
                owner,
                chained,
                other,
            });
        }
    }

    let pending = store
        .pending_sends(PendingSendOwner {
            account_id: owner,
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        })
        .map_err(|_| "cannot read pending sends")?;
    let mut pending_sends = blake3::Hasher::new();
    for row in &pending {
        let payload = open_payload(
            device,
            owner,
            DeliveryId::from_bytes(*row.request_id.as_bytes()),
            &row.sealed,
        )?;
        let (peer, text_digest) = direct_intent(&payload)?;
        if !view.peers().contains_key(&peer)
            || !views
                .accepted_contact_since_published(owner, peer)
                .map_err(|_| "cannot read pending composer contact")?
        {
            return Err("pending composer intent does not target an accepted fixture peer");
        }
        add_record(
            &mut pending_sends,
            &(
                row.request_id.as_bytes(),
                row.created_at_ms,
                row.state == PendingSendState::Failed,
                row.error_code.as_deref(),
                peer,
                text_digest,
            ),
        )?;
    }
    let mut delivery_digest = blake3::Hasher::new();
    let mut delivery_count = 0;
    let mut cursor = None;
    loop {
        let (deliveries, next) = store
            .outbox()
            .pending_account_page(owner, cursor, PAGE)
            .map_err(|_| "cannot read pending deliveries")?;
        for delivery in deliveries {
            let packet = &delivery.envelope;
            let source = if packet.kind == PacketKind::GENERIC {
                let source = store
                    .outbox()
                    .payload_source(packet.delivery_id)
                    .map_err(|_| "cannot read pending delivery source")?
                    .ok_or("pending delivery source is missing")?;
                Some(payload_digest(device, owner, packet.delivery_id, &source)?)
            } else {
                None
            };
            add_record(
                &mut delivery_digest,
                &(
                    packet.delivery_id,
                    packet.delivery_revision,
                    packet.packet_id,
                    packet.expires_at_ms,
                    source,
                ),
            )?;
            delivery_count += 1;
        }
        let Some(next) = next else { break };
        cursor = Some(next);
    }

    let chat = store
        .chat_locks()
        .try_settings(owner)
        .map_err(|_| "cannot read chat lock preferences")?;
    let versions = store
        .own_account_backup_versions()
        .state(owner)
        .map_err(|_| "cannot read backup versions")?;
    Ok(Records {
        owner,
        device: identity.device_id(),
        generation: identity.device_generation(),
        manifest: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        dm: dm_records(store, owner, device)?,
        contacts: RecordDigest {
            count: view.peers().len() as u64,
            digest: *contacts.finalize().as_bytes(),
        },
        selected_backups,
        found_backups,
        held_backups,
        pending_sends: RecordDigest {
            count: pending.len() as u64,
            digest: *pending_sends.finalize().as_bytes(),
        },
        pending_deliveries: RecordDigest {
            count: delivery_count,
            digest: *delivery_digest.finalize().as_bytes(),
        },
        spaces: RecordDigest {
            count: memberships.len() as u64,
            digest: *spaces.finalize().as_bytes(),
        },
        read_receipts_enabled: store
            .mailbox()
            .receipt_preference(owner)
            .map_err(|_| "cannot read read-receipt preference")?
            == ReceiptPreference::Enabled,
        chat_lock_entry_hidden: chat.entry_hidden,
        chat_lock_has_code: chat.code.is_some(),
        backup_reservations: versions.reserved_counter,
        backup_floors: BackupFloors {
            signed: versions.signed_floor.map(|floor| Backup {
                version: floor.version,
                ciphertext: floor.ciphertext_hash,
            }),
            adopted: versions.adopted_floor,
        },
        backup_documents: backup_documents(store.data_dir())?,
        queue_clock_ms: store.queue_clock().total_ms(),
    })
}

fn compare(expected: &Records, mut reopened: Records) -> Check<()> {
    if reopened.queue_clock_ms < expected.queue_clock_ms
        || reopened.backup_reservations < expected.backup_reservations
    {
        return Err("a durable counter regressed");
    }
    reopened.queue_clock_ms = expected.queue_clock_ms;
    reopened.backup_reservations = expected.backup_reservations;
    for (same, error) in [
        (
            reopened.dm == expected.dm,
            "reopened DM archive differs from baseline",
        ),
        (
            reopened.contacts == expected.contacts,
            "reopened contact evidence differs from baseline",
        ),
        (
            reopened.spaces == expected.spaces,
            "reopened Space membership differs from baseline",
        ),
        (
            reopened.pending_sends == expected.pending_sends,
            "reopened pending sends differ from baseline",
        ),
        (
            reopened.pending_deliveries == expected.pending_deliveries,
            "reopened pending deliveries differ from baseline",
        ),
        (
            reopened.backup_documents == expected.backup_documents,
            "reopened backup documents differ from baseline",
        ),
        (
            reopened.backup_floors == expected.backup_floors,
            "reopened backup floors differ from baseline",
        ),
    ] {
        if !same {
            return Err(error);
        }
    }
    if reopened != *expected {
        return Err("reopened logical records differ from the private 0.0.3 baseline");
    }
    Ok(())
}

#[test]
#[ignore = "requires a closed disposable 0.0.3 profile copy and its private logical baseline"]
fn reopen_003() -> Check<()> {
    let fixture =
        PathBuf::from(env::var_os("HUB_003_FIXTURE").ok_or("HUB_003_FIXTURE is required")?);
    let baseline =
        PathBuf::from(env::var_os("HUB_003_EXPECTED").ok_or("HUB_003_EXPECTED is required")?);
    validate_release(
        &fixture,
        &baseline,
        env::var_os("HUB_003_RECORD_BASELINE").is_some(),
    )
}

fn validate_release(fixture: &Path, baseline: &Path, recording: bool) -> Check<()> {
    validate_release_from(fixture, baseline, recording, &env::temp_dir())
}

fn validate_release_from(
    fixture: &Path,
    baseline: &Path,
    recording: bool,
    temp_root: &Path,
) -> Check<()> {
    if recording {
        return Err("baseline recording is unavailable during release validation");
    }
    let fixture = require_fixture(fixture)?;
    let mut expected = validate_fixture(&fixture, baseline)?;
    let temp_root = plain_path(temp_root, true, "scratch root is missing or unsafe")?;
    if temp_root.starts_with(&fixture) {
        return Err("scratch must be independent of the fixture");
    }
    let scratch = scratch_directory(&temp_root)?;
    copy_fixture(&fixture, scratch.path())?;
    let snapshot = || {
        let app = open_fixture(scratch.path())?;
        capture(&app)
    };
    let after = snapshot()?;
    let queue_clock_ms = after.queue_clock_ms;
    let backup_reservations = after.backup_reservations;
    compare(&expected, after)?;
    expected.queue_clock_ms = queue_clock_ms;
    expected.backup_reservations = backup_reservations;
    compare(&expected, snapshot()?)
}

#[test]
fn fixture_validator_rejects_missing_fixture() {
    let directory = tempfile::tempdir().unwrap();
    let expected = directory.path().join("expected.json");
    private_file(&expected).unwrap().write_all(b"{}").unwrap();
    assert_eq!(
        validate_fixture(&directory.path().join("missing"), &expected).err(),
        Some("fixture is missing")
    );
}

#[test]
fn fixture_validator_rejects_missing_logical_record() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("fixture");
    private_directory(&fixture).unwrap();
    let expected = directory.path().join("expected.json");
    fs::write(fixture.join(MARKER), "disposable fixture\n").unwrap();
    private_file(&expected).unwrap().write_all(b"{}").unwrap();
    assert_eq!(
        validate_fixture(&fixture, &expected).err(),
        Some("baseline is missing a required logical record")
    );
}

#[test]
fn fixture_validator_rejects_a_baseline_inside_the_fixture() {
    let fixture = scratch_directory(&env::temp_dir()).unwrap();
    fs::write(fixture.path().join(MARKER), "disposable fixture\n").unwrap();
    let baseline = fixture.path().join("expected.json");
    fs::write(&baseline, "{}").unwrap();
    assert_eq!(
        validate_fixture(fixture.path(), &baseline).err(),
        Some("baseline must be kept independently of the fixture")
    );
}

#[test]
fn fixture_validator_copies_backup_evidence() {
    let source = scratch_directory(&env::temp_dir()).unwrap();
    let copy = scratch_directory(&env::temp_dir()).unwrap();
    fs::create_dir(source.path().join("vault")).unwrap();
    for file in [
        "hub.redb",
        "identity.current",
        hub_store::data_key::DATA_KEY_FILE,
        ".hub.lock",
        "backup-settings.json",
        "backup-preferences.json",
        "restore-backup-anchor.bin",
    ] {
        fs::write(source.path().join(file), file).unwrap();
    }
    copy_fixture(source.path(), copy.path()).unwrap();
    for file in [
        "backup-settings.json",
        "backup-preferences.json",
        "restore-backup-anchor.bin",
    ] {
        assert!(
            copy.path().join(file).is_file(),
            "{file} must accompany the copy"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            copy.path().metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            copy.path()
                .join(BACKUP_SETTINGS)
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let checkout = scratch_directory(&env::temp_dir()).unwrap();
    fs::create_dir(checkout.path().join(".git")).unwrap();
    assert_eq!(
        scratch_directory(checkout.path()).err(),
        Some("fixture and baseline must be outside the checkout")
    );
}

#[cfg(unix)]
#[test]
fn fixture_validator_rejects_shared_source() {
    use std::os::unix::fs::PermissionsExt;
    let parent = scratch_directory(&env::temp_dir()).unwrap();
    let fixture = parent.path().join("fixture");
    private_directory(&fixture).unwrap();
    fs::write(fixture.join(MARKER), "disposable fixture\n").unwrap();
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        require_fixture(&fixture).err(),
        Some("fixture must be private to its owner")
    );
}

#[test]
fn fixture_validator_requires_a_closed_profile_and_existing_baseline() {
    let directory = scratch_directory(&env::temp_dir()).unwrap();
    let fixture = directory.path().join("fixture");
    private_directory(&fixture).unwrap();
    fs::write(fixture.join(MARKER), "disposable fixture\n").unwrap();
    let baseline = directory.path().join("missing.json");
    assert_eq!(
        validate_release(&fixture, &baseline, true),
        Err("baseline recording is unavailable during release validation")
    );
    assert_eq!(
        validate_release(&fixture, &baseline, false),
        Err("baseline is missing or unsafe")
    );
    assert!(!baseline.exists());
    assert_eq!(
        copy_fixture(&fixture, directory.path()),
        Err("fixture instance lock is missing or unsafe")
    );
    assert!(!fixture.join(".hub.lock").exists());
    let lock = private_file(&fixture.join(".hub.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(
        copy_fixture(&fixture, directory.path()),
        Err("fixture is in use or cannot be locked")
    );
}

struct SeedAccount {
    app: Arc<HubApp>,
    owner: AccountId,
    device: Arc<DeviceKeyBundle>,
}

impl SeedAccount {
    fn new(path: &Path) -> Self {
        private_directory(path).unwrap();
        let password = VaultPassword::new(TEST_PASSWORD);
        hub_store::data_key::unlock_or_create_with_password(path, &password).unwrap();
        let app = open_fixture(path).unwrap();
        app.create_account(hub_app::InitialVaultProtector::Password(&password))
            .unwrap();
        let device = app.unlock_local_device_password(&password, 0).unwrap();
        let owner = device.identity().account_id();
        let root = app
            .store()
            .vault()
            .unlock_root_password(VaultKey::new(owner, VaultRecordKind::Root), &password, 0)
            .unwrap();
        let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
        let authority = app.current_manifest_authority(owner).unwrap();
        friend_setup::install_local(
            &app,
            &mnemonic,
            device.signing_device(),
            authority.operations(),
        );
        Self {
            app,
            owner,
            device: device.into_shared_signing_device(),
        }
    }

    fn authority(&self) -> hub_app::CurrentManifestAuthority {
        self.app.current_manifest_authority(self.owner).unwrap()
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
        self.app
            .store()
            .hub_cards()
            .local_route_card(self.owner)
            .unwrap()
            .unwrap()
    }

    fn pending_owner(&self) -> PendingSendOwner {
        PendingSendOwner {
            account_id: self.owner,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
        }
    }
}

async fn seed_contact(local: &SeedAccount, peer: &SeedAccount) {
    for (account, other) in [(local, peer), (peer, local)] {
        let authority = other.authority();
        let root = other
            .app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(other.owner, VaultRecordKind::Root),
                &VaultPassword::new(TEST_PASSWORD),
                0,
            )
            .unwrap();
        let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
        friend_setup::install_peer(
            &account.app,
            &mnemonic,
            &other.device,
            authority.operations(),
        );
    }
    let request = peer
        .app
        .friend_authoring()
        .request(
            peer.device.as_ref(),
            peer.authority(),
            &peer.card(),
            &local.card(),
            hub_core::friend::FriendDisplayName::new("TEST peer".to_owned()).unwrap(),
            1_000,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    request_admission::admit(
        Arc::clone(&local.app),
        &local.device,
        &request.request,
        peer.authority().operations(),
        1_500,
    )
    .await
    .unwrap();
    local
        .app
        .friend_authoring()
        .accept(
            local.device.as_ref(),
            local.authority(),
            &local.card(),
            peer.owner,
            request.request_id,
            2_500,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
}

fn seed_backup(account: &SeedAccount, selected: bool) {
    use hub_core::{
        account_state_export::ExportPreferences,
        bounded::{BoundedString, BoundedVec},
    };
    let store = account.app.store();
    let root = store
        .vault()
        .unlock_root_password(
            VaultKey::new(account.owner, VaultRecordKind::Root),
            &VaultPassword::new(TEST_PASSWORD),
            0,
        )
        .unwrap();
    let export = account
        .app
        .export_account_state(
            Some(&root),
            ExportPreferences {
                language: BoundedString::new("en".to_owned()).unwrap(),
                theme: BoundedString::new("dark".to_owned()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: Some(!selected),
                nicknames: BoundedVec::new(vec![]).unwrap(),
                spaces: BoundedVec::new(vec![]).unwrap(),
                desktop_documents: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            },
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let verified = verify_account_backup(export.bytes(), account.owner).unwrap();
    let version = verified.envelope().unsigned.metadata.backup_version;
    let versions = store.own_account_backup_versions();
    versions
        .observe_signed_floor(account.owner, &verified)
        .unwrap();
    versions.observe_adopted(account.owner, version).unwrap();
    store
        .backup_buddies()
        .hold(account.owner, account.owner, export.bytes(), 2_600)
        .unwrap();
    if selected {
        store
            .account_backup_adoptions()
            .pick(account.owner, export.bytes())
            .unwrap();
    }
    let directory = store.data_dir();
    for (name, value) in [
        (
            BACKUP_SETTINGS,
            serde_json::json!({"protectTrustedFriends": !selected}),
        ),
        (
            BACKUP_PREFERENCES,
            serde_json::json!({
                "accountId": data_encoding::HEXLOWER.encode(account.owner.as_bytes()),
                "language": "en", "theme": "dark", "documents": [], "spaces": []
            }),
        ),
    ] {
        hub_store::data_key::write_document(
            directory,
            name,
            &serde_json::to_vec(&serde_json::json!({"version": 1, "value": value})).unwrap(),
        )
        .unwrap();
    }
    hub_store::data_key::write_document(
        directory,
        BACKUP_ANCHOR,
        &postcard::to_allocvec(&version).unwrap(),
    )
    .unwrap();
}

async fn seed_profile(
    account: &SeedAccount,
    peer: &SeedAccount,
    selected: bool,
) -> hub_store::SendRequestId {
    use hub_core::{
        direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
        wire::ContentType,
    };
    seed_contact(account, peer).await;
    account
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&account.device),
            account.authority(),
            peer.owner,
            ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
            &DirectMessage::encode_text("TEST 0.0.3 queued DM", None, [63; 16]).unwrap(),
            3_000,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    account
        .app
        .scoped_rooms()
        .create_space(&account.device, "TEST 0.0.3 Space", 3_100)
        .unwrap();
    let request = hub_store::SendRequestId::from_bytes([7; 16]);
    let intent = serde_json::to_vec(&FixtureDirectIntent {
        v: 1,
        kind: FixtureSendKind::Direct,
        peer_account_id: data_encoding::HEXLOWER.encode(peer.owner.as_bytes()),
        text: TEST_DRAFT.to_owned(),
    })
    .unwrap();
    let sealed = hub_crypto::seal_outbox_payload(
        &account.device,
        account.owner,
        DeliveryId::from_bytes(*request.as_bytes()),
        &intent,
        &mut hub_crypto::OsEntropy,
    )
    .unwrap()
    .encode()
    .unwrap();
    let store = account.app.store();
    store
        .put_pending_send(account.pending_owner(), request, 3_200, &sealed)
        .unwrap();
    if selected {
        store
            .mark_pending_send(
                account.pending_owner(),
                request,
                PendingSendState::Failed,
                None,
            )
            .unwrap();
    }
    store
        .mailbox()
        .set_receipt_preference(account.owner, ReceiptPreference::Disabled)
        .unwrap();
    seed_backup(account, selected);
    request
}

fn write_baseline(path: &Path, records: &Records) -> Check<()> {
    let mut file = private_file(path).map_err(|_| "cannot create independent TEST baseline")?;
    let bytes = serde_json::to_vec_pretty(records).map_err(|_| "cannot encode TEST baseline")?;
    file.write_all(&bytes)
        .map_err(|_| "cannot write TEST baseline")
}

fn enqueue_dm_without_source(app: &Arc<HubApp>, peer: &SeedAccount, owner: PendingSendOwner) {
    use hub_core::{
        direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
        wire::{ContentType, PayloadClass},
    };
    let local = app.current_manifest_authority(owner.account_id).unwrap();
    let peer_authority = peer.authority();
    let password = VaultPassword::new(TEST_PASSWORD);
    let device = app.unlock_local_device_password(&password, 0).unwrap();
    let sender = hub_store::SenderSelector {
        account_id: owner.account_id,
        device_id: owner.device_id,
        device_generation: owner.device_generation,
    };
    // Use the signed legacy-free outbox primitive to inject the missing source
    // fault in this scratch copy. The app authoring gate always seals a source.
    app.store()
        .outbox()
        .enqueue_new(
            sender,
            peer.owner,
            &mut hub_crypto::OsEntropy,
            |allocation, entropy| {
                hub_crypto::encrypt_packet_with_nonce(
                    device.signing_device(),
                    local.manifest(),
                    peer_authority.manifest(),
                    hub_crypto::PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 3_300,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &DirectMessage::encode_text("TEST outbox source fault", None, [64; 16])
                        .unwrap(),
                    entropy,
                )
            },
        )
        .unwrap();
}

#[tokio::test]
async fn fixture_validator_populated_profiles() -> Check<()> {
    let scratch = scratch_directory(&env::temp_dir())?;
    let release_root = env::var_os("HUB_003_SEED_DIR").map(PathBuf::from);
    let root = if let Some(root) = &release_root {
        let revision = std::process::Command::new("git")
            .args(["rev-parse", "--short=9", "HEAD"])
            .output()
            .map_err(|_| "cannot verify fixture seeding revision")?;
        if !revision.status.success() || revision.stdout.strip_suffix(b"\n") != Some(b"e7ef0c183") {
            return Err("persistent TEST profiles must be seeded by release 0.0.3");
        }
        let root = plain_path(root, true, "disposable TEST output directory is missing")?;
        if root.file_name().and_then(|name| name.to_str()) != Some("pkg-G0-fixture")
            || fs::read_dir(&root)
                .map_err(|_| "cannot inspect TEST output directory")?
                .next()
                .is_some()
        {
            return Err("persistent TEST output needs an empty pkg-G0-fixture directory");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if root
                .metadata()
                .map_err(|_| "cannot check TEST output permissions")?
                .permissions()
                .mode()
                & 0o777
                != 0o700
            {
                return Err("persistent TEST output directory must have mode 700");
            }
        }
        root
    } else {
        scratch.path().to_path_buf()
    };
    let peer = SeedAccount::new(&scratch.path().join("peer"));
    for (label, selected) in [("queued", false), ("selected", true)] {
        let source = root.join(label);
        let baseline = root.join(format!("{label}.json"));
        let account = SeedAccount::new(&source);
        let request = seed_profile(&account, &peer, selected).await;
        let expected = capture(&account.app)?;
        assert_eq!(expected.dm.count, 1);
        assert!(expected.pending_deliveries.count > 0);
        assert_eq!(expected.pending_sends.count, 1);
        let mut pending = blake3::Hasher::new();
        add_record(
            &mut pending,
            &(
                request.as_bytes(),
                3_200_u64,
                selected,
                None::<&str>,
                peer.owner,
                *blake3::hash(TEST_DRAFT.as_bytes()).as_bytes(),
            ),
        )?;
        assert_eq!(
            expected.pending_sends.digest,
            *pending.finalize().as_bytes()
        );
        assert_eq!(expected.contacts.count, 1);
        assert_eq!(expected.spaces.count, 1);
        assert!(!expected.held_backups.is_empty());
        let (mut meta, bytes) = account
            .app
            .store()
            .backup_buddies()
            .held_files(account.owner)
            .unwrap()
            .chained
            .unwrap();
        meta.backup_version.counter += 1;
        assert_eq!(
            held_backup(account.owner, &meta, &bytes).err(),
            Some("held backup metadata version disagrees with its signed file")
        );
        assert_eq!(expected.selected_backups.len(), usize::from(selected));
        assert!(
            expected.backup_floors.signed.is_some() && expected.backup_floors.adopted.is_some()
        );
        assert!(expected.backup_reservations > 0);
        write_baseline(&baseline, &expected)?;
        drop(account);
        private_file(&source.join(MARKER))
            .unwrap()
            .write_all(b"disposable fixture\n")
            .unwrap();
        if release_root.is_some() {
            continue;
        }
        validate_release(&source, &baseline, false)?;
        let copy = scratch_directory(&env::temp_dir())?;
        copy_fixture(&source, copy.path())?;
        let app = open_fixture(copy.path())?;
        let owner = PendingSendOwner {
            account_id: expected.owner,
            device_id: expected.device,
            device_generation: expected.generation,
        };
        fs::remove_file(copy.path().join(BACKUP_SETTINGS)).unwrap();
        assert_eq!(
            compare(&expected, capture(&app)?),
            Err("reopened backup documents differ from baseline")
        );
        copy_file(&source, copy.path(), BACKUP_SETTINGS)?;
        let state = if selected {
            PendingSendState::Failed
        } else {
            PendingSendState::Queued
        };
        let changed = if selected {
            PendingSendState::Queued
        } else {
            PendingSendState::Failed
        };
        app.store()
            .mark_pending_send(owner, request, changed, None)
            .unwrap();
        assert_eq!(
            compare(&expected, capture(&app)?),
            Err("reopened pending sends differ from baseline")
        );
        app.store()
            .mark_pending_send(owner, request, state, None)
            .unwrap();
        app.store().discard_pending_send(owner, request).unwrap();
        assert_eq!(
            compare(&validate_fixture(&source, &baseline)?, capture(&app)?),
            Err("reopened pending sends differ from baseline")
        );
        let before_floor_change = capture(&app)?;
        let floor = expected.backup_floors.adopted.unwrap();
        app.store()
            .own_account_backup_versions()
            .observe_adopted(
                expected.owner,
                AccountBackupVersion {
                    counter: floor.counter + 1,
                    ..floor
                },
            )
            .unwrap();
        assert_eq!(
            compare(&before_floor_change, capture(&app)?),
            Err("reopened backup floors differ from baseline")
        );
        enqueue_dm_without_source(&app, &peer, owner);
        assert_eq!(
            capture(&app).err(),
            Some("pending delivery source is missing")
        );
    }
    Ok(())
}

#[test]
fn fixture_validator_reopens_an_independent_test_copy() -> Check<()> {
    let directory = tempfile::tempdir().map_err(|_| "cannot create disposable TEST profile")?;
    let source = directory.path().join("source");
    private_directory(&source).map_err(|_| "cannot create source directory")?;
    fs::write(source.join(MARKER), "disposable fixture\n").map_err(|_| "cannot mark fixture")?;
    hub_store::data_key::unlock_or_create_with_password(
        &source,
        &VaultPassword::new(TEST_PASSWORD),
    )
    .map_err(|_| "cannot create disposable TEST data-key vault")?;
    let app = open_fixture(&source)?;
    app.create_account(hub_app::InitialVaultProtector::Password(
        &VaultPassword::new(TEST_PASSWORD),
    ))
    .map_err(|_| "cannot create TEST account")?;
    let expected = capture(&app)?;
    drop(app);

    let baseline = directory.path().join("expected.json");
    let mut serialized =
        serde_json::to_value(&expected).map_err(|_| "cannot encode TEST baseline")?;
    private_file(&baseline)
        .and_then(|mut file| file.write_all(serialized.to_string().as_bytes()))
        .map_err(|_| "cannot write TEST baseline")?;
    #[cfg(unix)]
    {
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(source.join(".hub.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let directory = fs::File::open(&source).unwrap();
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        directory.set_modified(stamp).unwrap();
        assert_eq!(
            validate_release_from(&source, &baseline, false, &source),
            Err("scratch must be independent of the fixture")
        );
        assert_eq!(directory.metadata().unwrap().modified().unwrap(), stamp);
    }
    let copy = directory.path().join("copy");
    fs::create_dir(&copy).map_err(|_| "cannot create copy directory")?;
    copy_fixture(&require_fixture(&source)?, &copy)?;
    let app = open_fixture(&copy)?;
    compare(&validate_fixture(&source, &baseline)?, capture(&app)?)?;
    assert!(serialized.as_object_mut().unwrap().remove("dm").is_some());
    fs::write(&baseline, serialized.to_string()).map_err(|_| "cannot remove TEST record")?;
    assert_eq!(
        validate_fixture(&source, &baseline).err(),
        Some("baseline is missing a required logical record")
    );
    Ok(())
}
