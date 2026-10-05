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
        let _operation = self.operations.lock().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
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
        self.build_snapshot(account, revision)
    }

    /// Test round 1, T9: the small profile photo this device holds of
    /// `account_id` -- the local account's, a friend's or a Space member's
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
        assert!(state.profile_avatar(account_id).unwrap().is_empty());
        assert!(matches!(
            state.profile_avatar("not an account".to_owned()),
            Err(DesktopStateError::InvalidAccountId)
        ));
    }
}
