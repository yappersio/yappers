use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MobileAudioState {
    pub supported: bool,
    pub active: bool,
    pub session_key: Option<u64>,
    pub route: Option<String>,
    pub speaker: bool,
    pub aec_available: Option<bool>,
    pub aec_enabled: Option<bool>,
    pub bluetooth_permission_needed: bool,
    pub muted: bool,
    pub idle_muted: bool,
    pub service_active: bool,
    pub notification_visible: bool,
    pub capture_active: bool,
    /// Rust DSP observation, supplied after matching the native session, never Kotlin telemetry.
    #[serde(default)]
    pub speech_activity: Option<u64>,
    pub error: Option<String>,
}

#[tauri::command]
pub(crate) async fn mobile_audio_state() -> Result<MobileAudioState, String> {
    #[cfg(target_os = "android")]
    return tokio::task::spawn_blocking(|| crate::android_audio::route_state(None, None))
        .await
        .map_err(|_| "audio_failed".to_owned())?;
    #[cfg(target_os = "ios")]
    return tokio::task::spawn_blocking(|| crate::ios_audio::route_state(None, None))
        .await
        .map_err(|_| "audio_failed".to_owned())?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Ok(MobileAudioState::default())
}
#[tauri::command]
pub(crate) async fn mobile_audio_set_speaker(
    speaker: bool,
    expected_session_key: u64,
) -> Result<MobileAudioState, String> {
    #[cfg(target_os = "android")]
    return tokio::task::spawn_blocking(move || {
        crate::android_audio::route_state(Some(speaker), Some(expected_session_key))
    })
    .await
    .map_err(|_| "audio_failed".to_owned())?;
    #[cfg(target_os = "ios")]
    return tokio::task::spawn_blocking(move || {
        crate::ios_audio::route_state(Some(speaker), Some(expected_session_key))
    })
    .await
    .map_err(|_| "audio_failed".to_owned())?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (speaker, expected_session_key);
        Ok(MobileAudioState::default())
    }
}
