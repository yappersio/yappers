use std::sync::Mutex;

/// A notice the startup screen shows once. The only one is iOS's: backup exclusion failed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct StartupStoreNotice {
    kind: &'static str,
}

impl StartupStoreNotice {
    #[cfg(target_os = "ios")]
    pub(crate) fn ios_backup_exclusion_failed() -> Self {
        Self {
            kind: "ios_backup_exclusion_failed",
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
pub(crate) async fn get_startup_store_notice(
    app: tauri::AppHandle,
) -> Result<Option<StartupStoreNotice>, &'static str> {
    use tauri::Manager;
    if let Some(startup) = app.try_state::<crate::startup_recovery::DesktopStartup>() {
        startup.wait_for_open().await;
    }
    app.try_state::<StartupStoreNoticeState>()
        .ok_or("store_unavailable")?
        .pending()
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
            kind: "ios_backup_exclusion_failed",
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
        assert!(state.acknowledge("ios_backup_exclusion_failed").unwrap());
        assert_eq!(state.pending().unwrap(), None);
        assert!(state.acknowledge("ios_backup_exclusion_failed").unwrap());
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
            serde_json::json!({ "kind": "ios_backup_exclusion_failed" })
        );
    }
}
