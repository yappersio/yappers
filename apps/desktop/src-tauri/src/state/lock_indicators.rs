//! 0.0.1 test #171: the content-free facts a lock screen may show about what
//! this device is doing while the app is locked. Counts and the connection
//! mode only, never a name, a message, a Space or a friend: the lock layer
//! must say nothing that its T30 rule hides.
use serde::Serialize;

use super::{ConnectionPrivacy, DesktopState};

/// What the lock screen may show while the app is locked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockIndicatorsResponse {
    /// Spaces this device keeps available for their members.
    pub mirrored_spaces: u32,
    /// Friends whose encrypted backup this device holds.
    pub held_backups: u32,
    /// The account endpoint sends everything through relays (privacy mode).
    pub private_mode: bool,
}

impl DesktopState {
    /// Reads local preferences and held-copy metadata only: nothing decrypts,
    /// fetches or contacts anyone, so the lock screen can show it before an
    /// unlock.
    pub fn lock_indicators(&self) -> LockIndicatorsResponse {
        let mirrored_spaces = u32::try_from(self.mirror_spaces.current().len()).unwrap_or(u32::MAX);
        let held_backups = self
            .app
            .backup_buddies_status()
            .map(|status| {
                status
                    .buddies
                    .iter()
                    .filter(|buddy| buddy.holding.is_some())
                    .count()
            })
            .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX));
        LockIndicatorsResponse {
            mirrored_spaces,
            held_backups,
            private_mode: self.connection_privacy_get().connection_privacy
                == ConnectionPrivacy::Private,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lock_indicators_report_content_free_counts_and_the_connection_mode() {
        let directory = tempfile::tempdir().unwrap();
        let room = super::super::encode_id(&[7; 32]);
        let mirrors: serde_json::Value =
            serde_json::from_str(&format!(r#"{{"{room}":{{"limitBytes":null}}}}"#)).unwrap();
        super::super::settings_file::write_sealed_settings_file(
            &directory.path().join("mirror-spaces.json"),
            &mirrors,
        )
        .unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(
            state.lock_indicators(),
            LockIndicatorsResponse {
                mirrored_spaces: 1,
                held_backups: 0,
                private_mode: false,
            }
        );
        state
            .connection_privacy_set(ConnectionPrivacy::Private)
            .await
            .expect("save the mode");
        assert!(state.lock_indicators().private_mode);
    }
}
