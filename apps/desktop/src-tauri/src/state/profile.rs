use hub_app::ProfileTextUpdate;
use hub_core::{
    bounded::BoundedString,
    limits::{ABOUT_STATUS_BYTES, DISPLAY_NAME_BYTES},
};

use super::{DesktopState, DesktopStateError, map_profile_authoring_error, now_ms};

impl DesktopState {
    pub async fn update_profile(
        &self,
        display_name: String,
        about: String,
        status: String,
    ) -> Result<super::AppSnapshot, DesktopStateError> {
        let update = validate_profile(display_name, about, status)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.lock().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result =
            self.app
                .profile_authoring()
                .set_text(device.signing_device(), update, now_ms()?);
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
}

fn validate_profile(
    display_name: String,
    about: String,
    status: String,
) -> Result<ProfileTextUpdate, DesktopStateError> {
    let display_name = display_name.trim();
    if display_name.is_empty() {
        return Err(DesktopStateError::InvalidDisplayName);
    }
    if display_name.len() > DISPLAY_NAME_BYTES {
        return Err(DesktopStateError::DisplayNameTooLong);
    }
    Ok(ProfileTextUpdate {
        display_name: BoundedString::new(display_name.to_owned())
            .map_err(|_| DesktopStateError::DisplayNameTooLong)?,
        about: optional_text(about)?,
        status: optional_text(status)?,
    })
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
}
