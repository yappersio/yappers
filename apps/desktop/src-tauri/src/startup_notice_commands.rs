use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupStoreNotice {
    kind: &'static str,
    chosen_path: String,
    legacy_path: String,
}

impl StartupStoreNotice {
    #[cfg(target_os = "ios")]
    pub(crate) fn ios_backup_exclusion_failed() -> Self {
        Self {
            kind: "ios_backup_exclusion_failed",
            chosen_path: String::new(),
            legacy_path: String::new(),
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn from_resolution(resolved: &hub_store::DataDirResolution) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let hub_store::DataDirNotice::LegacyStoreAlsoPresent { legacy_dir } =
                resolved.notice.as_ref()?;
            Some(Self {
                kind: "legacy_linux_store",
                chosen_path: resolved.data_dir.path().to_string_lossy().into_owned(),
                legacy_path: legacy_dir.to_string_lossy().into_owned(),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = resolved;
            None
        }
    }
}

/// Kept only by the process; acknowledgement never writes a preference/store/marker.
pub(crate) struct StartupStoreNoticeState {
    notice: Option<StartupStoreNotice>,
    acknowledged: Mutex<bool>,
}

impl StartupStoreNoticeState {
    pub(crate) fn new(notice: Option<StartupStoreNotice>) -> Self {
        Self {
            notice,
            acknowledged: Mutex::new(false),
        }
    }

    fn pending(&self) -> Result<Option<StartupStoreNotice>, &'static str> {
        let acknowledged = self
            .acknowledged
            .lock()
            .map_err(|_| "startup_notice_unavailable")?;
        Ok(if *acknowledged {
            None
        } else {
            self.notice.clone()
        })
    }

    fn acknowledge(&self, kind: &str) -> Result<bool, &'static str> {
        if self
            .notice
            .as_ref()
            .is_none_or(|notice| notice.kind != kind)
        {
            return Ok(false);
        }
        *self
            .acknowledged
            .lock()
            .map_err(|_| "startup_notice_unavailable")? = true;
        Ok(true)
    }
}

#[tauri::command]
pub(crate) fn get_startup_store_notice(
    state: tauri::State<'_, StartupStoreNoticeState>,
) -> Result<Option<StartupStoreNotice>, &'static str> {
    state.pending()
}

#[tauri::command]
pub(crate) fn acknowledge_startup_store_notice(
    state: tauri::State<'_, StartupStoreNoticeState>,
    kind: String,
) -> Result<bool, &'static str> {
    state.acknowledge(&kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> StartupStoreNoticeState {
        StartupStoreNoticeState::new(Some(StartupStoreNotice {
            kind: "legacy_linux_store",
            chosen_path: "/new".into(),
            legacy_path: "/old".into(),
        }))
    }

    #[test]
    fn reading_does_not_consume_the_notice_before_display() {
        let state = state();
        assert_eq!(state.pending().unwrap(), state.pending().unwrap());
        assert!(state.pending().unwrap().is_some());
    }

    #[test]
    fn acknowledged_notice_is_gone_for_every_later_reader_in_the_process() {
        let state = state();
        assert!(state.acknowledge("legacy_linux_store").unwrap());
        assert_eq!(state.pending().unwrap(), None);
        assert!(state.acknowledge("legacy_linux_store").unwrap());
    }

    #[test]
    fn unknown_acknowledgement_cannot_drop_the_known_notice() {
        let state = state();
        assert!(!state.acknowledge("future_unknown_kind").unwrap());
        assert!(state.pending().unwrap().is_some());
        assert_eq!(StartupStoreNoticeState::new(None).pending().unwrap(), None);
    }

    #[test]
    fn notice_uses_only_the_separate_startup_ipc_shape() {
        let notice = state().pending().unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(notice).unwrap(),
            serde_json::json!({
                "kind": "legacy_linux_store", "chosenPath": "/new", "legacyPath": "/old",
            })
        );
    }
}
