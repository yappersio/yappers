//! In-process tests for soundboard S3, a Space's sound pack
//! (`super::space_sounds`): authoring, the clips' custody and reads, the
//! permit arm and the holder notices' checks, through
//! [`super::ScopedRoomUseCases`] and a real [`FilesystemBlobStore`] on a temp
//! directory. No network session anywhere in this file.
//!
//! `TestAccount`/`setup_space`/`setup_space_membership`/`sync_space_scope`
//! are trimmed copies of `space_avatar_tests`'s own, as sibling test modules
//! in this crate each keep theirs.

use std::sync::Arc;

use hub_audio::{SoundClipError, SoundClipTrim, decode_sound_clip};
use hub_core::{
    ids::{AccountId, CiphertextBlobHash, RoomId, RoomOperationId},
    limits::{SOUND_CLIP_MAX_SOURCE_BYTES, SPACE_SOUND_PACK_MAX},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomSoundClipRef, RoomSoundFormat, RoomSoundName, RoomSpaceSoundAddedAction,
    },
    room_scoped_session::{RoomScopedAttachmentPermitRefusal, RoomScopedSoundHaveEntry},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_room::ScopedRejectReason;
use hub_store::{LocalIdentity, MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwnerKind};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedRoomError, ScopedSpaceSoundAdded,
    attachment_permit::ScopedAttachmentPermitOutcome,
    authoring, governance,
    space_sounds::{announced_space_sound_content_ids, derive_space_sound_content_id},
};

struct TestAccount {
    _dir: tempfile::TempDir,
    _staging_dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    blobs: FilesystemBlobStore,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
            .await
            .expect("load blob store");
        let staging_dir = tempfile::tempdir().expect("create staging directory");
        Self {
            _dir: dir,
            _staging_dir: staging_dir,
            app,
            identity,
            unlocked,
            blobs,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// Adds `source`, trimmed to `trim`, to `room_id`'s pack as `name`.
    async fn add_sound(
        &self,
        room_id: RoomId,
        name: &str,
        source: Vec<u8>,
        trim: SoundClipTrim,
        now_ms: u64,
    ) -> Result<ScopedSpaceSoundAdded, ScopedRoomError> {
        self.app
            .scoped_rooms()
            .add_space_sound(
                self.device(),
                &self.blobs,
                room_id,
                name,
                Some("\u{1f514}"),
                source,
                trim,
                self._staging_dir.path(),
                now_ms,
            )
            .await
    }

    /// Signs `clip` into `room_id`'s pack as `name` with no blob work: a
    /// record whose clip this device need not hold.
    fn seed_sound(
        &self,
        room_id: RoomId,
        name: &str,
        clip: RoomSoundClipRef,
        now_ms: u64,
    ) -> RoomOperationId {
        let action = RoomSpaceSoundAddedAction {
            version: WireVersion::new(),
            name: RoomSoundName::new(name.to_owned()).unwrap(),
            emoji: None,
            clip,
            ext: Default::default(),
        };
        self.app
            .scoped_rooms()
            .commit_space_sound_added(self.device(), room_id, &action, now_ms)
            .expect("seed a sound record")
    }

    fn is_held(&self, blob_hash: [u8; 32]) -> bool {
        self.app
            .store()
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes(blob_hash))
            .unwrap()
    }
}

/// Creates a Space as `owner` alone. Consumes `base_ms`.
fn setup_space(owner: &TestAccount, base_ms: u64) -> RoomId {
    owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap()
        .room_id
}

/// [`setup_space`], plus admits `member`'s accepted join. Consumes
/// `base_ms .. base_ms + 30`.
fn setup_space_membership(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
    let room_id = setup_space(owner, base_ms);
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member.account_id(), base_ms + 10)
        .unwrap();
    sync_space_scope(owner, member, room_id);
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .unwrap();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    room_id
}

/// Imports `room_id`'s Space-governance operations from `from` into `into`.
fn sync_space_scope(from: &TestAccount, into: &TestAccount, room_id: RoomId) {
    let report = into
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space sync rejected: {report:?}"
    );
}

/// A mono 48 kHz PCM16 WAV of a 440 Hz tone at half scale, `duration_ms`
/// long.
fn tone_wav(duration_ms: u32) -> Vec<u8> {
    const RATE: u32 = 48_000;
    let samples = RATE / 1_000 * duration_ms;
    let data_len = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for index in 0..samples {
        let t = index as f32 / RATE as f32;
        let sample = (f32::sin(t * 440.0 * std::f32::consts::TAU) * 0.5 * 32767.0) as i16;
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// A clip reference naming `marker`'s hash, which no device holds.
fn unheld_clip(marker: u8) -> RoomSoundClipRef {
    RoomSoundClipRef {
        version: WireVersion::new(),
        format: RoomSoundFormat::OGG_OPUS,
        blob_hash: [marker; 32],
        bytes: 1_000,
        duration_ms: 1_000,
    }
}

/// `sound_id`'s live record as `account` holds it.
fn sound_clip(
    account: &TestAccount,
    room_id: RoomId,
    sound_id: RoomOperationId,
) -> RoomSoundClipRef {
    governance::state(&account.app, room_id)
        .unwrap()
        .space_sound(sound_id)
        .expect("the sound is live")
        .clip
}

/// The content id is BLAKE3 `derive_key("hub.space-sound-content-id.v1",
/// room_id || blob_hash)`.
#[test]
fn the_space_sound_content_id_is_golden() {
    let content_id = derive_space_sound_content_id(RoomId::from_bytes([1; 32]), [2; 32]);
    assert_eq!(
        data_encoding::HEXLOWER.encode(content_id.as_bytes()),
        "d130ca47ad8f2752030176d5afa33a4d107e33a85d532dd5243ce8bf1e76645f"
    );
    assert_ne!(
        derive_space_sound_content_id(RoomId::from_bytes([3; 32]), [2; 32]),
        content_id,
        "another Space keeps the same clip under its own content id"
    );
}

/// The owner adds a sound from a WAV: the pack lists it as held, the clip
/// is owned as the upload under its content id, and its bytes read back
/// verified and decode.
#[tokio::test]
async fn an_owner_adds_a_sound_the_pack_lists_it_held_and_its_clip_reads_back() {
    let owner = TestAccount::create("sound-owner-1").await;
    let room_id = setup_space(&owner, 1_000);

    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .expect("the owner adds a sound");
    assert!(added.measured_lufs.is_finite(), "{added:?}");
    assert!(added.applied_gain_db.is_finite(), "{added:?}");

    let pack = owner.app.scoped_rooms().space_sounds(room_id).unwrap();
    assert_eq!(pack.len(), 1);
    let sound = &pack[0];
    assert_eq!(sound.sound_id, added.sound_id);
    assert_eq!(sound.name, "Bell");
    assert_eq!(sound.emoji.as_deref(), Some("\u{1f514}"));
    assert_eq!(sound.duration_ms, 900);
    assert_eq!(sound.uploader_account_id, owner.account_id());
    assert_eq!(sound.created_at_ms, 1_100);
    assert!(sound.available, "{sound:?}");

    let clip = sound_clip(&owner, room_id, added.sound_id);
    assert_eq!(clip.bytes, sound.bytes);
    let content_id = derive_space_sound_content_id(room_id, clip.blob_hash);
    let owners = owner
        .app
        .store()
        .physical_blobs()
        .owners(
            PhysicalBlobKey::from_bytes(clip.blob_hash),
            MAX_PHYSICAL_BLOB_OWNERS,
        )
        .unwrap();
    assert!(
        owners
            .iter()
            .any(|owner| owner.kind == PhysicalBlobOwnerKind::ScopedAttachment(content_id)),
        "{owners:?}"
    );

    let bytes = owner
        .app
        .scoped_rooms()
        .space_sound_clip(&owner.blobs, room_id, added.sound_id)
        .await
        .unwrap()
        .expect("the clip is held");
    assert_eq!(bytes.len(), clip.bytes as usize);
    assert_eq!(blake3::hash(&bytes).as_bytes(), &clip.blob_hash);
    assert_eq!(decode_sound_clip(&bytes).unwrap().duration_ms(), 900);
}

/// A member without `MANAGE_SOUNDS` is refused before any blob work; once
/// a role gives it `MANAGE_SOUNDS`, it adds a sound.
/// Real-network rank 49: a sound added while a call runs is queued for the call's clip loader
/// at once, so the person who added it can play it without waiting for the next join.
#[tokio::test]
async fn an_added_sound_is_queued_for_decoding() {
    let owner = TestAccount::create("sound-owner-queued").await;
    let room_id = setup_space(&owner, 1_000);
    let added = owner
        .add_sound(
            room_id,
            "Late",
            tone_wav(600),
            SoundClipTrim::new(0, 500),
            1_100,
        )
        .await
        .expect("the owner adds a sound");
    let wanted = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        owner.app.soundboard_clips().next_wanted(),
    )
    .await
    .expect("the added sound is queued for the clip loader");
    assert_eq!(wanted, (room_id, added.sound_id));
}

#[tokio::test]
async fn a_member_adds_a_sound_only_with_a_manage_sounds_role() {
    let owner = TestAccount::create("sound-owner-2").await;
    let member = TestAccount::create("sound-member-2").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);

    let hashes_before = member.blobs.list_ciphertext_hashes().await.unwrap();
    let refused = member
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::SoundPermissionDenied
            ))
        ),
        "{refused:?}"
    );
    assert_eq!(
        member.blobs.list_ciphertext_hashes().await.unwrap(),
        hashes_before,
        "a refused add imports no clip"
    );

    let owner_rooms = owner.app.scoped_rooms();
    let sounds_role = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Sounds",
            RoomPermissions::MANAGE_SOUNDS,
            Default::default(),
            2_000,
        )
        .expect("define the sound managers' role");
    owner_rooms
        .assign_role(
            owner.device(),
            room_id,
            sounds_role,
            member.account_id(),
            2_010,
        )
        .expect("assign it to the member");
    sync_space_scope(&owner, &member, room_id);

    let added = member
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            2_100,
        )
        .await
        .expect("a sound manager adds a sound");
    let pack = member.app.scoped_rooms().space_sounds(room_id).unwrap();
    assert_eq!(pack.len(), 1);
    assert_eq!(pack[0].sound_id, added.sound_id);
    assert_eq!(pack[0].uploader_account_id, member.account_id());
    assert!(pack[0].available);
}

/// A pack of `SPACE_SOUND_PACK_MAX` live sounds refuses the next add before
/// any decode or blob work: the source given is not audio at all.
#[tokio::test]
async fn a_full_sound_pack_refuses_the_next_add_before_any_blob_work() {
    let owner = TestAccount::create("sound-owner-3").await;
    let room_id = setup_space(&owner, 1_000);
    for index in 0..SPACE_SOUND_PACK_MAX {
        let at_ms = 1_100 + index as u64;
        owner.seed_sound(room_id, &format!("Seed {index}"), unheld_clip(7), at_ms);
    }
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .space_sounds(room_id)
            .unwrap()
            .len(),
        SPACE_SOUND_PACK_MAX
    );

    let hashes_before = owner.blobs.list_ciphertext_hashes().await.unwrap();
    let refused = owner
        .add_sound(
            room_id,
            "One more",
            vec![0; 16],
            SoundClipTrim::new(0, 900),
            1_200,
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::SoundPackFull { max }) if max == SPACE_SOUND_PACK_MAX
        ),
        "{refused:?}"
    );
    assert_eq!(
        owner.blobs.list_ciphertext_hashes().await.unwrap(),
        hashes_before
    );
}

/// An update renames a sound and keeps its clip; a sound that is not live
/// cannot be updated.
#[tokio::test]
async fn updating_a_sound_renames_it_and_keeps_its_clip() {
    let owner = TestAccount::create("sound-owner-4").await;
    let room_id = setup_space(&owner, 1_000);
    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    let before = owner.app.scoped_rooms().space_sounds(room_id).unwrap();

    owner
        .app
        .scoped_rooms()
        .update_space_sound(owner.device(), room_id, added.sound_id, "Gong", None, 1_200)
        .expect("the owner renames the sound");
    let after = owner.app.scoped_rooms().space_sounds(room_id).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].sound_id, added.sound_id);
    assert_eq!(after[0].name, "Gong");
    assert_eq!(after[0].emoji, None);
    assert_eq!(after[0].bytes, before[0].bytes);
    assert_eq!(after[0].duration_ms, before[0].duration_ms);
    assert!(after[0].available);

    let unknown = RoomOperationId::from_bytes([5; 32]);
    let refused = owner.app.scoped_rooms().update_space_sound(
        owner.device(),
        room_id,
        unknown,
        "Nope",
        None,
        1_300,
    );
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::SoundNotFound { sound_id, .. }) if sound_id == unknown
        ),
        "{refused:?}"
    );
}

/// "My sounds": a Space allows members' own sounds until a sound manager
/// turns them off, and a member synced with the Space reads the same. A
/// member without `MANAGE_SOUNDS` cannot change it.
#[tokio::test]
async fn a_sound_manager_turns_members_own_sounds_off_and_on() {
    let owner = TestAccount::create("sound-owner-personal").await;
    let member = TestAccount::create("sound-member-personal").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    assert!(owner_rooms.space_personal_sounds_allowed(room_id));
    assert!(member_rooms.space_personal_sounds_allowed(room_id));

    let refused =
        member
            .app
            .scoped_rooms()
            .set_space_personal_sounds(member.device(), room_id, false, 1_100);
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::SoundPermissionDenied
            ))
        ),
        "{refused:?}"
    );
    assert!(member_rooms.space_personal_sounds_allowed(room_id));

    owner_rooms
        .set_space_personal_sounds(owner.device(), room_id, false, 1_200)
        .expect("the owner turns members' own sounds off");
    assert!(!owner_rooms.space_personal_sounds_allowed(room_id));
    sync_space_scope(&owner, &member, room_id);
    assert!(!member_rooms.space_personal_sounds_allowed(room_id));

    owner_rooms
        .set_space_personal_sounds(owner.device(), room_id, true, 1_300)
        .expect("the owner turns them back on");
    sync_space_scope(&owner, &member, room_id);
    assert!(owner_rooms.space_personal_sounds_allowed(room_id));
    assert!(member_rooms.space_personal_sounds_allowed(room_id));
}

/// "My sounds": 0.0.2 does not know the setting, so it stores one by any
/// member and the member's next record rests on it. Another device stores
/// both: the setting without effect, as its author lacks `MANAGE_SOUNDS`, and
/// the next record with its own.
#[tokio::test]
async fn a_members_own_sounds_setting_never_holds_back_its_next_record() {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        room_scoped_control::{RoomScopedControlAction, SpacePersonalSoundsSet},
        room_scoped_governance::{
            GovernanceHeader, GovernanceRecord, SpaceField, SubjectKey, SubjectWrite,
        },
        room_scoped_operation::{RoomScopedOperationUnsigned, derive_room_scoped_operation_id},
    };

    let owner = TestAccount::create("sound-owner-kept").await;
    let member = TestAccount::create("sound-member-kept").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    owner_rooms
        .set_everyone_permissions(
            owner.device(),
            room_id,
            RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::INVITE),
            1_050,
        )
        .expect("everyone may invite");
    sync_space_scope(&owner, &member, room_id);

    // The honest client refuses to sign it (see
    // `a_sound_manager_turns_members_own_sounds_off_and_on`), so this is the
    // member's next record as a modified one signs it.
    let space = authoring::space_scope(room_id);
    let newest = authoring::fetch_scope_operations(member.app.store(), space)
        .unwrap()
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_account_id == member.account_id())
        .max_by_key(|operation| operation.unsigned.id_body.author_seq)
        .expect("the member's own records");
    let membership = governance::state(&member.app, room_id)
        .unwrap()
        .membership(member.account_id())
        .expect("the member joined");
    let action = RoomScopedControlAction::space_personal_sounds_set(&SpacePersonalSoundsSet {
        version: WireVersion::new(),
        allowed: false,
        ext: Default::default(),
    })
    .unwrap();
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![SubjectWrite {
            subject: SubjectKey::SpaceField(SpaceField::PersonalSounds),
            supersedes: BoundedVec::new(Vec::new()).unwrap(),
        }])
        .unwrap(),
        reads: BoundedVec::new(Vec::new()).unwrap(),
        authority: BoundedVec::new(vec![membership]).unwrap(),
        ext: Default::default(),
    };
    let mut id_body = newest.unsigned.id_body;
    id_body.author_seq += 1;
    id_body.previous_operation_id = Some(newest.unsigned.operation_id);
    id_body.causal_parents = BoundedVec::new(Vec::new()).unwrap();
    id_body.created_at_ms = 1_100;
    id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(&GovernanceRecord { header, action }).unwrap())
            .unwrap();
    let setting = member
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let setting_id = setting.unsigned.operation_id;
    let report = member_rooms
        .import_operations(room_id, vec![setting], Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");

    let invite = member_rooms
        .invite(
            member.device(),
            room_id,
            AccountId::from_bytes([0x5c; 32]),
            1_200,
        )
        .expect("the member invites")
        .invite_operation;
    assert_eq!(
        invite.unsigned.id_body.previous_operation_id,
        Some(setting_id)
    );
    sync_space_scope(&member, &owner, room_id);

    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state.ineffective_reason(setting_id),
        Some(ScopedRejectReason::SoundPermissionDenied)
    );
    assert!(state.is_effective(invite.unsigned.operation_id));
    assert!(owner_rooms.space_personal_sounds_allowed(room_id));
}

/// Removing a sound drops it from the pack; its clip stays held while
/// another live sound names the same blob and is released with the last.
#[tokio::test]
async fn removing_a_sound_releases_its_clip_unless_another_live_sound_shares_it() {
    let owner = TestAccount::create("sound-owner-5").await;
    let room_id = setup_space(&owner, 1_000);
    let rooms = owner.app.scoped_rooms();
    let first = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    let second = owner
        .add_sound(
            room_id,
            "Bell again",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_200,
        )
        .await
        .unwrap();
    let clip = sound_clip(&owner, room_id, first.sound_id);
    assert_eq!(
        sound_clip(&owner, room_id, second.sound_id).blob_hash,
        clip.blob_hash,
        "the same source and trim make the same clip"
    );

    rooms
        .remove_space_sound(owner.device(), room_id, first.sound_id, 1_300)
        .expect("the owner removes the first sound");
    let pack = rooms.space_sounds(room_id).unwrap();
    assert_eq!(pack.len(), 1);
    assert_eq!(pack[0].sound_id, second.sound_id);
    assert!(
        owner.is_held(clip.blob_hash),
        "the clip stays while a live sound names it"
    );

    rooms
        .remove_space_sound(owner.device(), room_id, second.sound_id, 1_400)
        .expect("the owner removes the second sound");
    assert!(rooms.space_sounds(room_id).unwrap().is_empty());
    assert!(
        !owner.is_held(clip.blob_hash),
        "the clip is released with its last sound"
    );

    let again = rooms.remove_space_sound(owner.device(), room_id, second.sound_id, 1_500);
    assert!(
        matches!(again, Err(ScopedRoomError::SoundNotFound { .. })),
        "{again:?}"
    );
}

/// A clip is returned only when the held blob matches its record's hash
/// and byte count; a record whose byte count the held blob does not match,
/// or whose clip is not held, returns nothing.
#[tokio::test]
async fn a_sound_clip_is_returned_only_when_it_matches_its_record() {
    let owner = TestAccount::create("sound-owner-6").await;
    let room_id = setup_space(&owner, 1_000);
    let rooms = owner.app.scoped_rooms();
    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    let clip = sound_clip(&owner, room_id, added.sound_id);
    let tampered = owner.seed_sound(
        room_id,
        "Tampered",
        RoomSoundClipRef {
            bytes: clip.bytes + 1,
            ..clip
        },
        1_200,
    );
    let unheld = owner.seed_sound(room_id, "Unheld", unheld_clip(9), 1_300);

    assert!(
        rooms
            .space_sound_clip(&owner.blobs, room_id, added.sound_id)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        rooms
            .space_sound_clip(&owner.blobs, room_id, tampered)
            .await
            .unwrap(),
        None,
        "bytes that do not match the record are never returned"
    );
    assert_eq!(
        rooms
            .space_sound_clip(&owner.blobs, room_id, unheld)
            .await
            .unwrap(),
        None
    );
}

/// The permit arm: a member is granted a live sound's clip this device
/// custodies, with the clip's own hash and byte count; a non-member, a
/// clip not custodied here and a removed sound are refused.
#[tokio::test]
async fn space_sound_permits_go_to_members_for_live_custodied_sounds() {
    let owner = TestAccount::create("sound-owner-7").await;
    let member = TestAccount::create("sound-member-7").await;
    let stranger = TestAccount::create("sound-stranger-7").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    let clip = sound_clip(&owner, room_id, added.sound_id);
    let unheld = owner.seed_sound(room_id, "Unheld", unheld_clip(9), 1_200);
    let permit = |peer: AccountId, origin: RoomOperationId| {
        rooms
            .resolve_scoped_attachment_permit(room_id, peer, origin, None)
            .unwrap()
    };

    assert_eq!(
        permit(member.account_id(), added.sound_id),
        ScopedAttachmentPermitOutcome::Granted {
            channel_id: None,
            content_id: derive_space_sound_content_id(room_id, clip.blob_hash),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(clip.blob_hash),
            ciphertext_bytes: u64::from(clip.bytes),
        }
    );
    assert_eq!(
        permit(stranger.account_id(), added.sound_id),
        ScopedAttachmentPermitOutcome::Refused(
            RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE
        )
    );
    assert_eq!(
        permit(member.account_id(), unheld),
        ScopedAttachmentPermitOutcome::Refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED)
    );

    rooms
        .remove_space_sound(owner.device(), room_id, added.sound_id, 1_300)
        .unwrap();
    assert_eq!(
        permit(member.account_id(), added.sound_id),
        ScopedAttachmentPermitOutcome::Refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE)
    );
}

/// A full eight-second source makes an eight-second sound; a source longer
/// than a clip is refused before a full decode (the webview trims first, the
/// host enforces the same bound, design 4.2), and a source over the 32 MiB
/// cap is refused before it is decoded.
#[tokio::test]
async fn an_eight_second_source_makes_a_sound_and_longer_or_oversized_ones_are_refused() {
    let owner = TestAccount::create("sound-owner-8").await;
    let room_id = setup_space(&owner, 1_000);
    let added = owner
        .add_sound(
            room_id,
            "Long",
            tone_wav(8_000),
            SoundClipTrim::new(0, 8_000),
            1_100,
        )
        .await
        .expect("an eight-second source makes a sound");
    let pack = owner.app.scoped_rooms().space_sounds(room_id).unwrap();
    assert_eq!(pack[0].sound_id, added.sound_id);
    assert_eq!(pack[0].duration_ms, 8_000);

    let longer = owner
        .add_sound(
            room_id,
            "Longer",
            tone_wav(9_000),
            SoundClipTrim::new(0, 8_000),
            1_150,
        )
        .await;
    assert!(
        matches!(
            longer,
            Err(ScopedRoomError::SoundClip(SoundClipError::Duration))
        ),
        "{longer:?}"
    );

    let hashes_before = owner.blobs.list_ciphertext_hashes().await.unwrap();
    let oversized = vec![0; usize::try_from(SOUND_CLIP_MAX_SOURCE_BYTES).unwrap() + 1];
    let refused = owner
        .add_sound(
            room_id,
            "Huge",
            oversized,
            SoundClipTrim::new(0, 1_000),
            1_200,
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::SoundClip(SoundClipError::TooLarge))
        ),
        "{refused:?}"
    );
    assert_eq!(
        owner.blobs.list_ciphertext_hashes().await.unwrap(),
        hashes_before
    );
}

/// This device announces only the sounds whose clips it custodies, and of
/// a peer's `SoundHave` keeps only entries whose content id is the one
/// their live sound's clip derives.
#[tokio::test]
async fn sound_have_entries_name_held_sounds_and_only_matching_entries_count() {
    let owner = TestAccount::create("sound-owner-9").await;
    let room_id = setup_space(&owner, 1_000);
    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    let unheld = owner.seed_sound(room_id, "Unheld", unheld_clip(9), 1_200);
    let state = governance::state(&owner.app, room_id).unwrap();
    let held_content_id = derive_space_sound_content_id(
        room_id,
        sound_clip(&owner, room_id, added.sound_id).blob_hash,
    );

    let entries = owner
        .app
        .scoped_rooms()
        .held_space_sound_entries(room_id, &state)
        .unwrap();
    assert_eq!(
        entries,
        vec![RoomScopedSoundHaveEntry {
            sound_id: added.sound_id,
            content_id: held_content_id,
        }]
    );

    let unheld_content_id = derive_space_sound_content_id(room_id, [9; 32]);
    let announced = [
        RoomScopedSoundHaveEntry {
            sound_id: added.sound_id,
            content_id: held_content_id,
        },
        RoomScopedSoundHaveEntry {
            sound_id: unheld,
            content_id: held_content_id,
        },
        RoomScopedSoundHaveEntry {
            sound_id: RoomOperationId::from_bytes([5; 32]),
            content_id: unheld_content_id,
        },
    ];
    assert_eq!(
        announced_space_sound_content_ids(room_id, &state, &announced),
        vec![held_content_id],
        "a mismatched content id and an unknown sound are ignored"
    );
}

/// A prefetch names at most eight of the playable sounds whose clips this
/// device lacks, never one it holds.
#[tokio::test]
async fn the_sound_prefetch_plan_names_at_most_eight_missing_clips() {
    let owner = TestAccount::create("sound-owner-10").await;
    let room_id = setup_space(&owner, 1_000);
    let added = owner
        .add_sound(
            room_id,
            "Bell",
            tone_wav(1_000),
            SoundClipTrim::new(0, 900),
            1_100,
        )
        .await
        .unwrap();
    for marker in 10..20_u8 {
        owner.seed_sound(
            room_id,
            &format!("Seed {marker}"),
            unheld_clip(marker),
            1_200 + u64::from(marker),
        );
    }

    let plan = owner
        .app
        .scoped_rooms()
        .space_sound_prefetch_plan(room_id)
        .unwrap();
    assert_eq!(plan.len(), 8);
    assert!(plan.iter().all(|reference| !reference.available));
    assert!(
        plan.iter()
            .all(|reference| reference.sound_id != added.sound_id)
    );
}
