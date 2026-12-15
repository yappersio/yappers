//! Private 0.0.3 profile gate. Use one distinct, password-protected TEST identity per
//! incompatible state and seed it through the old client. Close it and stage a private
//! copy outside the checkout. Put a TEST-0.0.3 file containing "disposable fixture" (one
//! line) in that copy. Use "G0-disposable-profile" as its test-only vault password.
//! For a headless seed, use the same password to seal the folder's data key.
//! For a desktop seed, run both builds with access to the TEST keystore credential.
//!
//! On the old build, run this ignored test with HUB_003_FIXTURE, HUB_003_EXPECTED and
//! HUB_003_RECORD_BASELINE=1. The baseline path must be new. Preserve it independently
//! of the profile. On the candidate, unset HUB_003_RECORD_BASELINE and run the ignored
//! test with the two paths. Run once per fixture. Both modes open a private scratch copy.

use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use hub_app::HubApp;
use hub_core::{
    account_backup::AccountBackupVersion,
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    receipt::ReceiptUnsigned,
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, VaultPassword, VaultRecordKind, account_backup::verify_account_backup,
    open_local_message_body, verify_receipt_for_manifest, verify_root_governance,
};
use hub_store::{PendingSendOwner, VaultKey, mailbox::receipt_intent::ReceiptPreference};
use serde::{Deserialize, Serialize};

type Check<T> = Result<T, &'static str>;
type Hash = [u8; 32];

const MARKER: &str = "TEST-0.0.3";
const TEST_PASSWORD: &str = "G0-disposable-profile";
const PAGE: usize = 100;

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
    require_fixture(fixture)?;
    let expected = plain_path(expected, false, "baseline is missing or unsafe")?;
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
    for required in [
        "hub.redb",
        "identity.current",
        hub_store::data_key::DATA_KEY_FILE,
    ] {
        copy_file(source, destination, required)?;
    }
    for optional in ["queue-clock", "time-floor"] {
        if source.join(optional).symlink_metadata().is_ok() {
            copy_file(source, destination, optional)?;
        }
    }
    let vault = plain_path(
        &source.join("vault"),
        true,
        "fixture vault directory is missing",
    )?;
    let target_vault = destination.join("vault");
    fs::create_dir(&target_vault).map_err(|_| "cannot make scratch vault directory")?;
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

fn copy_file(source: &Path, destination: &Path, name: &str) -> Check<()> {
    let input = plain_path(
        &source.join(name),
        false,
        "fixture file is missing or unsafe",
    )?;
    let mut input = fs::File::open(input).map_err(|_| "fixture file is unreadable")?;
    // create_new makes a new inode even when the supplied fixture itself used hard links.
    let mut output = fs::File::create_new(destination.join(name))
        .map_err(|_| "cannot create an independent scratch file")?;
    io::copy(&mut input, &mut output).map_err(|_| "cannot copy fixture file")?;
    Ok(())
}

fn open_fixture(directory: &Path) -> Check<HubApp> {
    let record = hub_store::data_key::read_data_key_record(directory)
        .ok_or("fixture data-key vault is missing or unreadable")?;
    if record.protector_kind() == hub_crypto::VaultProtectorKind::PasswordArgon2id {
        hub_store::data_key::unlock_or_create_with_password(
            directory,
            &VaultPassword::new(TEST_PASSWORD),
        )
        .map_err(|_| "fixture data-key vault did not unlock")?;
    }
    HubApp::open(Some(directory)).map_err(|_| "fixture startup failed")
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

fn capture(app: &HubApp) -> Check<Records> {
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
    for entry in view.space_directory().as_slice() {
        add_record(
            &mut spaces,
            &(
                entry.room_id,
                entry.membership_operation_id,
                entry.joined_at_ms,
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
        let read_slot = |(meta, bytes): (hub_store::HeldBackupMeta, Vec<u8>)| {
            backup(owner, &bytes, meta.ciphertext_hash)
        };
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
        add_record(
            &mut pending_sends,
            &(
                row.request_id.as_bytes(),
                row.created_at_ms,
                row.error_code.as_deref(),
                *blake3::hash(&row.sealed).as_bytes(),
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
            add_record(
                &mut delivery_digest,
                &(
                    packet.delivery_id,
                    packet.delivery_revision,
                    packet.packet_id,
                    packet.expires_at_ms,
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
            count: view.space_directory().len() as u64,
            digest: *spaces.finalize().as_bytes(),
        },
        read_receipts_enabled: store
            .mailbox()
            .receipt_preference(owner)
            .map_err(|_| "cannot read read-receipt preference")?
            == ReceiptPreference::Enabled,
        chat_lock_entry_hidden: chat.entry_hidden,
        chat_lock_has_code: chat.code.is_some(),
        backup_reservations: store
            .own_account_backup_versions()
            .state(owner)
            .map_err(|_| "cannot read backup counter")?
            .reserved_counter,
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
    let fixture = require_fixture(&fixture)?;
    let scratch = tempfile::tempdir().map_err(|_| "cannot create scratch fixture directory")?;
    if scratch
        .path()
        .canonicalize()
        .map_err(|_| "cannot resolve scratch path")?
        .starts_with(&fixture)
    {
        return Err("scratch must be independent of the fixture");
    }
    let recording = env::var("HUB_003_RECORD_BASELINE").as_deref() == Ok("1");
    let expected = if recording {
        None
    } else {
        Some(validate_fixture(&fixture, &baseline)?)
    };
    copy_fixture(&fixture, scratch.path())?;
    let snapshot = || {
        let app = open_fixture(scratch.path())?;
        capture(&app)
    };
    let after = snapshot()?;
    if let Some(mut expected) = expected {
        let queue_clock_ms = after.queue_clock_ms;
        let backup_reservations = after.backup_reservations;
        compare(&expected, after)?;
        expected.queue_clock_ms = queue_clock_ms;
        expected.backup_reservations = backup_reservations;
        return compare(&expected, snapshot()?);
    }
    let parent = baseline
        .parent()
        .ok_or("baseline needs an explicit directory")?;
    let parent = plain_path(parent, true, "baseline directory is missing or unsafe")?;
    if parent.starts_with(&fixture) {
        return Err("baseline must be kept independently of the fixture");
    }
    let name = baseline.file_name().ok_or("baseline needs a file name")?;
    let encoded = serde_json::to_vec_pretty(&after).map_err(|_| "cannot encode baseline")?;
    let mut file = fs::File::create_new(parent.join(name))
        .map_err(|_| "cannot create baseline; use a new private path")?;
    file.write_all(&encoded)
        .map_err(|_| "cannot write baseline")
}

#[test]
fn fixture_validator_rejects_missing_fixture() {
    let directory = tempfile::tempdir().unwrap();
    let expected = directory.path().join("expected.json");
    fs::write(&expected, "{}").unwrap();
    assert_eq!(
        validate_fixture(&directory.path().join("missing"), &expected).err(),
        Some("fixture is missing")
    );
}

#[test]
fn fixture_validator_rejects_missing_logical_record() {
    let directory = tempfile::tempdir().unwrap();
    let expected = directory.path().join("expected.json");
    fs::write(directory.path().join(MARKER), "disposable fixture\n").unwrap();
    fs::write(&expected, "{}").unwrap();
    assert_eq!(
        validate_fixture(directory.path(), &expected).err(),
        Some("baseline is missing a required logical record")
    );
}

#[test]
fn fixture_validator_reopens_an_independent_test_copy() -> Check<()> {
    let directory = tempfile::tempdir().map_err(|_| "cannot create disposable TEST profile")?;
    let source = directory.path().join("source");
    fs::create_dir(&source).map_err(|_| "cannot create source directory")?;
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
    fs::write(&baseline, serialized.to_string()).map_err(|_| "cannot write TEST baseline")?;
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
