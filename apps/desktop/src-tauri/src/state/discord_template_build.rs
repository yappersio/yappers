//! The Discord template import's build step (`crate::discord_template`): the
//! previewed layout as a new Space, through hub-app's ordinary authoring use
//! cases under one device unlock and one hold of `self.operations`.

use hub_app::{BlueprintPart, SpaceBlueprint};
use hub_core::ids::RoomId;

use crate::command_error::CommandError;

use super::scoped_spaces::{map_scoped_room_error, scoped_stale_binding};
use super::{DesktopState, DesktopStateError, now_ms};

impl DesktopState {
    /// Builds `blueprint` as a new Space owned by this account. Fails only
    /// when the Space itself cannot be made; each part that could not be is
    /// answered with its command error code.
    pub(crate) async fn scoped_create_space_from_blueprint(
        &self,
        blueprint: &SpaceBlueprint,
    ) -> Result<(RoomId, Vec<(BlueprintPart, &'static str)>), DesktopStateError> {
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let now = now_ms()?;
        let built = hub_app::run_store_work(|| {
            self.app.scoped_rooms().create_space_from_blueprint(
                device.signing_device(),
                blueprint,
                now,
            )
        })
        .map_err(map_scoped_room_error)?;
        let missing = built
            .missing
            .into_iter()
            .map(|missing| {
                let code = CommandError::from(map_scoped_room_error(missing.error)).code();
                (missing.part, code)
            })
            .collect();
        Ok((built.room_id, missing))
    }
}
