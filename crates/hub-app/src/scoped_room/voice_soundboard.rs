//! A Space voice call's soundboard authority (2026-11-18 design, sections
//! 1.4 and 3.3): what the voice session reads of the Space when it plays or
//! checks a play -- the sender device's key in its account's current
//! manifest, its `USE_SOUNDBOARD` and voice standing (and no timeout), the
//! playable pack, whether the Space lets members play their own "My
//! sounds", and whether the local account blocked the sender.
//! Each answer reads the Space's current state when asked, so a role change
//! or a removed sound takes effect on the next play; nothing is kept per
//! member.

use std::sync::{Arc, Weak};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
    soundboard::{SoundboardRunId, SoundboardScope},
    wire::Ed25519PublicKey,
};

use hub_room::GovernanceState;

use super::{blocks, governance, member_moderation, voice_presence::LocalVoiceParticipation};
use crate::{
    HubApp,
    audio_runtime::{SoundboardAuthority, SoundboardSetup},
};

/// See the module doc. Holds the app weakly: the voice session never keeps
/// it alive.
struct SpaceSoundboard {
    app: Weak<HubApp>,
}

impl SoundboardAuthority for SpaceSoundboard {
    fn device_key(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<Ed25519PublicKey> {
        let app = self.app.upgrade()?;
        let authority = app
            .scoped_rooms()
            .resolve_authority(room_id, account_id)
            .ok()?;
        authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
            .map(|entry| entry.signing_public_key)
    }

    fn may_play(&self, room_id: RoomId, channel_id: RoomChannelId, account_id: AccountId) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        governance::state(&app, room_id).is_ok_and(|state| may_play(&state, channel_id, account_id))
    }

    fn blocked(&self, account_id: AccountId) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| blocks::blocked_accounts(&app).contains(&account_id))
    }

    fn playable_clip(&self, room_id: RoomId, sound_id: RoomOperationId) -> Option<[u8; 32]> {
        let app = self.app.upgrade()?;
        let state = governance::state(&app, room_id).ok()?;
        state
            .playable_space_sounds()
            .find(|sound| sound.sound_id == sound_id)
            .map(|sound| sound.clip.blob_hash)
    }

    fn personal_sounds_allowed(&self, room_id: RoomId) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.scoped_rooms().space_personal_sounds_allowed(room_id))
    }
}

/// Whether `account_id` may play in `channel_id` now: a member with
/// `USE_SOUNDBOARD` and voice standing there, and not in timeout by this
/// device's clock -- a clip is heard as its voice would be.
pub(super) fn may_play(
    state: &GovernanceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> bool {
    state
        .permission_of(account_id)
        .is_some_and(|permissions| permissions.contains(RoomPermissions::USE_SOUNDBOARD))
        && state.voice_standing(account_id, channel_id).is_some()
        && member_moderation::timed_out_until(
            state,
            account_id,
            hub_core::time::unix_now_ms().unwrap_or_default(),
        )
        .is_none()
}

/// The soundboard of `local`'s voice session: the voice channel is the
/// scope, and the join's id this device's run in it.
pub(super) fn space_soundboard(
    app: &Arc<HubApp>,
    local: &LocalVoiceParticipation,
) -> SoundboardSetup {
    SoundboardSetup {
        scope: SoundboardScope::space(local.room_id, local.channel_id),
        run_id: SoundboardRunId::from_bytes(*local.join_id.as_bytes()),
        account_id: local.account_id,
        device: Arc::clone(&local.device),
        authority: Arc::new(SpaceSoundboard {
            app: Arc::downgrade(app),
        }),
        clips: app.soundboard_clips(),
    }
}
