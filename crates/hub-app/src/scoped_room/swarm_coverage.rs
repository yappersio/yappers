//! Swarm-only replica-order fixtures; excluded from every normal application build.
use super::{ScopedRoomUseCases, governance};
use hub_core::ids::{RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

impl ScopedRoomUseCases {
    /// Models a sibling's directory LEFT arriving before its Space governance.
    /// Uses the ordinary signed account writer and never changes the Room membership.
    pub fn swarm_directory_left(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, String> {
        let local = self.local_account_id().map_err(|e| e.to_string())?;
        let membership = governance::state(&self.app, room)
            .map_err(|e| e.to_string())?
            .membership(local)
            .ok_or("fixture requires current membership")?;
        self.record_space_left(device, room, membership, now_ms)
            .map_err(|e| e.to_string())?;
        Ok(membership)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_fixture_module_requires_swarm_hooks() {
        assert!(include_str!("mod.rs").lines().collect::<Vec<_>>().windows(2).any(|lines|
            lines == [r#"#[cfg(feature = "swarm-hooks")]"#, "mod swarm_coverage;"]));
    }

    #[test]
    fn directory_fixture_hides_without_ending_membership() {
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("swarm-directory-fixture");
        let created = app
            .create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let local = created.account().identity().account_id();
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device.signing_device(), "fixture", now)
            .unwrap()
            .room_id;
        let incarnation = rooms
            .swarm_directory_left(device.signing_device(), room, now + 1)
            .unwrap();
        let state = governance::state(&app, room).unwrap();
        assert!(state.is_member(local));
        assert_eq!(state.membership(local), Some(incarnation));
        assert!(super::super::space_directory::space_hidden(
            &rooms.space_directory().unwrap(),
            &state,
            local
        ));
    }
}
