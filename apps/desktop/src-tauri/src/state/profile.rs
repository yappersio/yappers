use hub_app::{ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate};
use hub_core::{
    bounded::BoundedString,
    domain::{ProfileBannerKey, ProfileSmallAvatar},
    limits::{ABOUT_STATUS_BYTES, DISPLAY_NAME_BYTES, PROFILE_SMALL_AVATAR_BYTES},
    profile_avatar::{SmallAvatarError, inspect_small_avatar},
};
use serde::Deserialize;

use super::{
    DesktopState, DesktopStateError, map_profile_authoring_error, now_ms, parse_account_id,
};

/// Test round 1, T9: what `update_profile` does with the profile photo; an
/// absent one keeps it.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProfileAvatarInput {
    /// A photo the frontend cropped and compressed: a still PNG, WebP or
    /// JPEG of at most 55,138 bytes and 512 pixels a side
    /// (`hub_core::profile_avatar`), in standard base64.
    Set {
        avatar_base64: String,
    },
    Remove,
}

/// C25: what `update_profile` does with the profile banner; an absent one
/// keeps it.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProfileBannerInput {
    /// A built-in backdrop's catalog key (`hub_core::domain::ProfileBannerKey`).
    Set {
        key: String,
    },
    Remove,
}

impl DesktopState {
    pub async fn update_profile(
        &self,
        display_name: String,
        about: String,
        status: String,
        avatar: Option<ProfileAvatarInput>,
        banner: Option<ProfileBannerInput>,
    ) -> Result<super::AppSnapshot, DesktopStateError> {
        let update = ProfileUpdate {
            avatar: avatar_update(avatar)?,
            banner: banner_update(banner)?,
            ..validate_profile(display_name, about, status)?
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            tracing::warn!(reason = "stale_device_binding", "profile update refused");
            #[cfg(target_os = "android")]
            super::android_profile_diagnostic("stale_device_binding", None);
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result = self
            .app
            .profile_authoring()
            .set(device.signing_device(), update, now_ms()?);
        device.lock();
        result.map_err(map_profile_authoring_error)?;

        let revision = self
            .revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.snapshot_for(account, revision)
    }

    /// Declares the local account automated (a bot) or a person
    /// (`hub_app::ProfileAuthoring::set_automated_account`): a bot account at every open, and
    /// the swarm's hook.
    pub async fn set_automated_account(&self, automated: bool) -> Result<(), DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result = self.app.profile_authoring().set_automated_account(
            device.signing_device(),
            automated,
            now_ms()?,
        );
        device.lock();
        result.map_err(map_profile_authoring_error)?;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Declares the local bot account AI-operated or not
    /// (`hub_app::ProfileAuthoring::set_ai_operated`, docs/design/bot-mcp.md 5.8): the bot host
    /// sets it while an MCP grant is active.
    pub async fn set_ai_operated(&self, ai_operated: bool) -> Result<(), DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result = self.app.profile_authoring().set_ai_operated(
            device.signing_device(),
            ai_operated,
            now_ms()?,
        );
        device.lock();
        result.map_err(map_profile_authoring_error)?;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Publishes the local bot account's slash commands
    /// (`hub_app::ProfileAuthoring::set_bot_commands`); `None` withdraws them. The bot host calls
    /// it with the script's commands and its own (`/ai-off`, `/ai-status` while AI-operated).
    pub async fn set_bot_commands(
        &self,
        commands: Option<hub_core::bot_commands::BotCommandList>,
    ) -> Result<(), DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result = self.app.profile_authoring().set_bot_commands(
            device.signing_device(),
            commands.as_ref(),
            now_ms()?,
        );
        device.lock();
        result.map_err(map_profile_authoring_error)?;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Test round 1, T9: the small profile photo this device holds of
    /// `account_id` -- the local account's, a friend's or a Space member's,
    /// or the preview a waiting friend request carried
    /// (`hub_app::HubApp::profile_avatar`) -- as its encoded bytes; empty
    /// when it holds none. Reads the store only: no device unlock, no
    /// operation lock.
    pub fn profile_avatar(&self, account_id: String) -> Result<Vec<u8>, DesktopStateError> {
        let account_id = parse_account_id(&account_id)?;
        let avatar = self
            .app
            .profile_avatar(account_id)
            .map_err(|_| DesktopStateError::ProfileAvatarUnavailable)?;
        Ok(avatar
            .map(ProfileSmallAvatar::into_inner)
            .unwrap_or_default())
    }
}

/// The text of a profile update, keeping the photo and the banner.
fn validate_profile(
    display_name: String,
    about: String,
    status: String,
) -> Result<ProfileUpdate, DesktopStateError> {
    let display_name = display_name.trim();
    if display_name.is_empty() {
        return Err(DesktopStateError::InvalidDisplayName);
    }
    if display_name.len() > DISPLAY_NAME_BYTES {
        return Err(DesktopStateError::DisplayNameTooLong);
    }
    Ok(ProfileUpdate {
        display_name: BoundedString::new(display_name.to_owned())
            .map_err(|_| DesktopStateError::DisplayNameTooLong)?,
        about: optional_text(about)?,
        status: optional_text(status)?,
        avatar: ProfileAvatarUpdate::Keep,
        banner: ProfileBannerUpdate::Keep,
        automated: None,
    })
}

/// What `banner` does to the profile banner; a key of no banner key's shape
/// is refused.
fn banner_update(
    banner: Option<ProfileBannerInput>,
) -> Result<ProfileBannerUpdate, DesktopStateError> {
    match banner {
        None => Ok(ProfileBannerUpdate::Keep),
        Some(ProfileBannerInput::Remove) => Ok(ProfileBannerUpdate::Remove),
        Some(ProfileBannerInput::Set { key }) => ProfileBannerKey::new(key)
            .map(ProfileBannerUpdate::Set)
            .map_err(|_| DesktopStateError::ProfileBannerInvalid),
    }
}

/// What `avatar` does to the profile photo; a photo that is no small avatar
/// is refused with its reason.
fn avatar_update(
    avatar: Option<ProfileAvatarInput>,
) -> Result<ProfileAvatarUpdate, DesktopStateError> {
    let avatar_base64 = match avatar {
        None => return Ok(ProfileAvatarUpdate::Keep),
        Some(ProfileAvatarInput::Remove) => return Ok(ProfileAvatarUpdate::Remove),
        Some(ProfileAvatarInput::Set { avatar_base64 }) => avatar_base64,
    };
    // Base64 takes four characters for every three bytes: a longer string
    // is refused before it is decoded.
    if avatar_base64.len() > PROFILE_SMALL_AVATAR_BYTES.div_ceil(3) * 4 {
        return Err(DesktopStateError::ProfileAvatarInvalid(
            SmallAvatarError::TooLarge,
        ));
    }
    let bytes = data_encoding::BASE64
        .decode(avatar_base64.as_bytes())
        .map_err(|_| DesktopStateError::ProfileAvatarInvalid(SmallAvatarError::Malformed))?;
    inspect_small_avatar(&bytes).map_err(DesktopStateError::ProfileAvatarInvalid)?;
    ProfileSmallAvatar::new(bytes)
        .map(ProfileAvatarUpdate::Set)
        .map_err(|_| DesktopStateError::ProfileAvatarInvalid(SmallAvatarError::TooLarge))
}

fn optional_text(
    value: String,
) -> Result<Option<BoundedString<ABOUT_STATUS_BYTES>>, DesktopStateError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > ABOUT_STATUS_BYTES {
        return Err(DesktopStateError::ProfileTextTooLong);
    }
    BoundedString::new(value.to_owned())
        .map(Some)
        .map_err(|_| DesktopStateError::ProfileTextTooLong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_input_is_trimmed_and_bounded_by_utf8_bytes() {
        let valid = validate_profile(
            "  Ada  ".to_owned(),
            " notes ".to_owned(),
            " ready ".to_owned(),
        )
        .unwrap();
        assert_eq!(valid.display_name.as_str(), "Ada");
        assert_eq!(valid.about.unwrap().as_str(), "notes");
        assert_eq!(valid.status.unwrap().as_str(), "ready");

        assert!(matches!(
            validate_profile("  ".to_owned(), String::new(), String::new()),
            Err(DesktopStateError::InvalidDisplayName)
        ));
        assert!(matches!(
            validate_profile("ü".repeat(65), String::new(), String::new()),
            Err(DesktopStateError::DisplayNameTooLong)
        ));
        assert!(matches!(
            validate_profile("Ada".to_owned(), "ü".repeat(2_049), String::new()),
            Err(DesktopStateError::ProfileTextTooLong)
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn desktop_profile_update_returns_real_projection() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();

        let snapshot = state
            .update_profile(
                "Ada".to_owned(),
                "building Hub".to_owned(),
                "available".to_owned(),
                None,
                None,
            )
            .await
            .unwrap();
        let super::super::AccountSnapshot::Ready(_) = &snapshot.account else {
            panic!("profile update requires a ready account")
        };
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["displayName"], "Ada");
        assert_eq!(encoded["account"]["profile"]["about"], "building Hub");
        assert_eq!(encoded["account"]["profile"]["status"], "available");
        assert_eq!(encoded["account"]["profile"]["revision"], 1);
    }

    /// The Settings toggle publishes the opt-in in the signed profile and the
    /// snapshot shows it; turning it back off publishes false again.
    #[cfg(windows)]
    #[tokio::test]
    async fn desktop_profile_poke_opt_in_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state
            .update_profile("Ada".to_owned(), String::new(), String::new(), None, None)
            .await
            .unwrap();
        let snapshot = state.set_poke_receive(true).await.unwrap();
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["acceptsPokes"], true);
        let account = encoded["account"]["accountId"].as_str().unwrap().to_owned();
        assert!(
            state
                .app
                .project_account(parse_account_id(&account).unwrap(), 1)
                .unwrap()
                .profile
                .is_some_and(|profile| profile.accepts_pokes)
        );
        let snapshot = state.set_poke_receive(false).await.unwrap();
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["acceptsPokes"], false);
    }

    /// The mobile failure was a successful password reseal followed by
    /// `profile_update_failed`. Exercise the production state binding and
    /// authoring path, including a reopened password vault, before changing it.
    #[cfg(windows)]
    #[tokio::test]
    async fn profile_avatar_save_survives_app_password_set_change_and_restart() {
        async fn save(state: &DesktopState, name: &str, photo: &[u8]) -> String {
            let result = state
                .update_profile(
                    name.to_owned(),
                    "password regression".to_owned(),
                    "available".to_owned(),
                    Some(set(photo)),
                    None,
                )
                .await;
            let snapshot = match result {
                Ok(snapshot) => snapshot,
                Err(mapped) => {
                    // Preserve the narrower cause in red test output rather
                    // than guessing from the deliberately bounded UI code.
                    let (device, binding) = state
                        .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
                        .await
                        .expect("diagnostic device unlock");
                    let _operation = state.operations.write().await;
                    let binding_current = state.device_binding_is_current(&binding, &device);
                    let update = ProfileUpdate {
                        avatar: avatar_update(Some(set(photo))).unwrap(),
                        ..validate_profile(name.to_owned(), String::new(), String::new()).unwrap()
                    };
                    let authoring = state.app.profile_authoring().set(
                        device.signing_device(),
                        update,
                        now_ms().unwrap(),
                    );
                    device.lock();
                    panic!(
                        "mapped={mapped:?}; binding_current={binding_current}; authoring={authoring:?}"
                    );
                }
            };
            let encoded = serde_json::to_value(snapshot).unwrap();
            assert_eq!(encoded["account"]["profile"]["displayName"], name);
            assert_eq!(encoded["account"]["profile"]["hasAvatar"], true);
            let account = encoded["account"]["accountId"].as_str().unwrap().to_owned();
            assert_eq!(state.profile_avatar(account.clone()).unwrap(), photo);
            account
        }

        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let created = state.create_account().await.unwrap();
        let words = created.backup_words.split_whitespace().collect::<Vec<_>>();
        let verification = created
            .verification_positions
            .map(|position| words[position].to_owned());
        state
            .confirm_account_backup(verification.to_vec())
            .await
            .unwrap();
        let baseline_photo = png(64, 64, 300);
        let password_photo = png(80, 80, 350);
        let account = save(&state, "Before password", &baseline_photo).await;
        state
            .app_password_set(None, "regression first".to_owned())
            .await
            .unwrap();
        assert_eq!(save(&state, "After set", &password_photo).await, account);
        state
            .app_password_set(
                Some("regression first".to_owned()),
                "regression second".to_owned(),
            )
            .await
            .unwrap();
        assert_eq!(save(&state, "After change", &baseline_photo).await, account);
        drop(state);

        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(state.app_password_keys_sealed());
        state
            .app_unlock("regression second".to_owned())
            .await
            .unwrap();
        assert_eq!(
            save(&state, "After restart", &password_photo).await,
            account
        );
        state
            .app_password_remove("regression second".to_owned())
            .await
            .unwrap();
        assert_eq!(save(&state, "After remove", &baseline_photo).await, account);
    }

    /// A PNG container of `width` x `height` and exactly `total` bytes, its
    /// `IDAT` filler: a small avatar's checks read no pixel and no CRC.
    fn png(width: u32, height: u32, total: usize) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [
            (b"IHDR", header),
            (b"IDAT", vec![0x78; total - 57]),
            (b"IEND", Vec::new()),
        ] {
            encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            encoded.extend_from_slice(kind);
            encoded.extend_from_slice(&data);
            encoded.extend_from_slice(&[0; 4]);
        }
        encoded
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn first_avatar_after_password_account_backup_is_durable() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let created = state
            .create_account_with_password(Some("initial profile regression".to_owned()))
            .await
            .unwrap();
        let words = created.backup_words.split_whitespace().collect::<Vec<_>>();
        let verification = created
            .verification_positions
            .map(|position| words[position].to_owned());
        state
            .confirm_account_backup(verification.to_vec())
            .await
            .unwrap();
        let photo = png(64, 64, 301);
        let snapshot = state
            .update_profile(
                "First profile".to_owned(),
                String::new(),
                "Custom status".to_owned(),
                Some(set(&photo)),
                None,
            )
            .await
            .expect("the first profile photo after backup must publish without retry");
        let encoded = serde_json::to_value(snapshot).unwrap();
        let account = encoded["account"]["accountId"].as_str().unwrap().to_owned();
        assert_eq!(encoded["account"]["profile"]["status"], "Custom status");
        assert_eq!(state.profile_avatar(account).unwrap(), photo);
    }

    fn set(bytes: &[u8]) -> ProfileAvatarInput {
        ProfileAvatarInput::Set {
            avatar_base64: data_encoding::BASE64.encode(bytes),
        }
    }

    /// Test round 1, T9: no photo input keeps the photo, and the frontend's
    /// remove and set inputs decode; a photo that is no small avatar, too
    /// long or no base64 is refused with its reason.
    #[test]
    fn profile_photo_input_is_decoded_and_checked() {
        assert!(matches!(avatar_update(None), Ok(ProfileAvatarUpdate::Keep)));
        let remove: ProfileAvatarInput =
            serde_json::from_value(serde_json::json!({ "kind": "remove" })).unwrap();
        assert!(matches!(
            avatar_update(Some(remove)),
            Ok(ProfileAvatarUpdate::Remove)
        ));
        let photo = png(64, 64, 300);
        let input: ProfileAvatarInput = serde_json::from_value(serde_json::json!({
            "kind": "set",
            "avatarBase64": data_encoding::BASE64.encode(&photo),
        }))
        .unwrap();
        let Ok(ProfileAvatarUpdate::Set(avatar)) = avatar_update(Some(input)) else {
            panic!("a valid photo is set");
        };
        assert_eq!(avatar.as_slice(), photo);

        let not_base64 = ProfileAvatarInput::Set {
            avatar_base64: "not base64!".to_owned(),
        };
        let too_long = ProfileAvatarInput::Set {
            avatar_base64: "A".repeat(80_000),
        };
        for (input, expected) in [
            (
                set(b"GIF89a\x10\x00\x10\x00"),
                SmallAvatarError::UnsupportedType,
            ),
            (set(&png(513, 64, 300)), SmallAvatarError::Dimensions),
            (
                set(&png(64, 64, PROFILE_SMALL_AVATAR_BYTES + 1)),
                SmallAvatarError::TooLarge,
            ),
            (not_base64, SmallAvatarError::Malformed),
            (too_long, SmallAvatarError::TooLarge),
        ] {
            match avatar_update(Some(input)) {
                Err(DesktopStateError::ProfileAvatarInvalid(error)) => assert_eq!(error, expected),
                other => panic!("{other:?}"),
            }
        }
    }

    /// Test round 1, T9: a photo set through `update_profile` shows in the
    /// snapshot and reads back as raw bytes; a rename keeps it, a removal
    /// leaves none, and an account id that is none is refused.
    #[cfg(windows)]
    #[tokio::test]
    async fn desktop_profile_photo_is_set_read_and_removed() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let photo = png(64, 64, 300);

        let snapshot = state
            .update_profile(
                "Ada".to_owned(),
                String::new(),
                String::new(),
                Some(set(&photo)),
                None,
            )
            .await
            .unwrap();
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["hasAvatar"], true);
        // R4-C-02: the photo's hash keys a view's read of it.
        let hash = encoded["account"]["profile"]["photoHash"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        let account_id = encoded["account"]["accountId"].as_str().unwrap().to_owned();
        assert_eq!(state.profile_avatar(account_id.clone()).unwrap(), photo);

        state
            .update_profile(
                "Ada Lovelace".to_owned(),
                String::new(),
                String::new(),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(state.profile_avatar(account_id.clone()).unwrap(), photo);

        let snapshot = state
            .update_profile(
                "Ada Lovelace".to_owned(),
                String::new(),
                String::new(),
                Some(ProfileAvatarInput::Remove),
                None,
            )
            .await
            .unwrap();
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["hasAvatar"], false);
        assert!(encoded["account"]["profile"]["photoHash"].is_null());
        assert!(state.profile_avatar(account_id).unwrap().is_empty());
        assert!(matches!(
            state.profile_avatar("not an account".to_owned()),
            Err(DesktopStateError::InvalidAccountId)
        ));
    }
}
