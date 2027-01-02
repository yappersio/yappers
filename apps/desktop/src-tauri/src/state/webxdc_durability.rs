//! Yapps compaction, the state side (review 6.1 C): publish the app's exported state as an
//! attachment message in the app room, then pin the same bundle in the next epoch with a carry
//! naming that message. Every member then starts the new epoch from the same bytes.

use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};

use super::{DesktopState, DesktopStateError};

/// The pin a compaction's state was exported under. Its operation id names one bundle in one
/// epoch, so nothing else has to be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactionBasis(pub(crate) RoomOperationId);

/// The refusal of a compaction whose app room was upgraded, reset or compacted meanwhile.
const STALE: DesktopStateError = DesktopStateError::Webxdc("webxdc_compact_stale");

impl DesktopState {
    /// [`Self::webxdc_compact_room`] for the Space and channel ids as the UI and the swarm
    /// probe name them.
    #[cfg_attr(not(feature = "swarm-hooks"), allow(dead_code))]
    pub(crate) async fn webxdc_compact_room_by_ids(
        &self,
        space_id: &str,
        channel_id: &str,
        state: Vec<u8>,
    ) -> Result<String, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(space_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(channel_id)?;
        let basis = self
            .webxdc_pin_operation(room_id, channel_id)?
            .map(CompactionBasis)
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        self.webxdc_compact_room(room_id, channel_id, basis, state)
            .await
    }

    /// Compacts the app room `channel_id` of `room_id` to `state`, the bytes the app's
    /// `exportState()` returned. Refused before anything is published without `install_app`,
    /// without a current pin, in a mode this build does not run, or for a state over the carry
    /// cap. The state belongs to the pin `basis` it was exported under: once another one is
    /// current, before the state is published or before the new pin is signed, the compaction is
    /// refused as `webxdc_compact_stale`. Returns the new pin's id.
    pub(crate) async fn webxdc_compact_room(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        basis: CompactionBasis,
        state: Vec<u8>,
    ) -> Result<String, DesktopStateError> {
        let scoped = self.app.scoped_rooms();
        if !scoped
            .can_install_app(room_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
        {
            return Err(super::scoped_spaces::map_scoped_room_error(
                hub_app::ScopedRoomError::Rejected(
                    hub_app::ScopedRejectReason::InstallAppPermissionDenied,
                ),
            ));
        }
        if state.is_empty() || state.len() as u64 > hub_core::webxdc_records::APP_CARRY_MAX_BYTES {
            return Err(DesktopStateError::Webxdc("webxdc_compact_too_large"));
        }
        let pin = scoped
            .channel_app_pin(room_id, channel_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        if pin.pin_operation_id != basis.0 {
            return Err(STALE);
        }
        // Only a room this build runs has a state it exported.
        if !pin.mode.is_supported() {
            return Err(DesktopStateError::Webxdc("webxdc_needs_newer_app"));
        }
        let bundle_message = pin
            .bundle_message
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        let carry = hub_app::AppCarryRequest {
            message: hub_core::ids::RoomOperationId::from_bytes([0; 32]),
            hash: *blake3::hash(&state).as_bytes(),
            size: state.len() as u64,
        };
        let published = self
            .scoped_send_app_state(
                &super::encode_id(room_id.as_bytes()),
                &super::encode_id(channel_id.as_bytes()),
                state,
            )
            .await?;
        let request = hub_app::ChannelAppPinRequest {
            bundle_hash: pin.bundle_hash,
            bundle_message,
            size: pin.size,
            name: pin.name,
            icon_hash: pin.icon_hash,
            reset_state: false,
            carry: Some(hub_app::AppCarryRequest {
                message: super::scoped_spaces::parse_scoped_operation_id(&published.operation_id)?,
                ..carry
            }),
            replaces: Some(basis.0),
        };
        #[cfg(test)]
        if let Some(gate) = test_gate() {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let result = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .set_channel_app(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    &request,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .map(|operation| super::encode_id(operation.as_bytes()))
                .map_err(|error| match error {
                    hub_app::ScopedRoomError::AppPinChanged => STALE,
                    error => super::scoped_spaces::map_scoped_room_error(error),
                })
        });
        device.lock();
        result
    }
}

/// Holds a test's compaction between its published state and its pin.
#[cfg(test)]
#[derive(Default)]
struct BeforePin {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[cfg(test)]
tokio::task_local! {
    static BEFORE_PIN: std::sync::Arc<BeforePin>;
}

#[cfg(test)]
fn test_gate() -> Option<std::sync::Arc<BeforePin>> {
    BEFORE_PIN.try_with(std::sync::Arc::clone).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rank 61: the owner compacts an app room. The carried state is published as a plain file
    /// (no `.xdc` bundle name), the room moves to its next epoch, and that epoch holds the
    /// carried state alone; an update written after it joins it.
    #[cfg(feature = "swarm-hooks")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn compacting_an_app_room_carries_its_state_into_the_next_epoch() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        let space = serde_json::to_value(
            state
                .scoped_create_space("Compaction Space".to_owned())
                .await
                .unwrap(),
        )
        .unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = state
            .scoped_create_app_channel(
                space.clone(),
                "app room".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap()
            .channel_id;
        state
            .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
                room_id: &space,
                channel_id: &channel,
                file_name: "room.xdc".to_owned(),
                bundle: b"PK a room bundle".to_vec(),
                name: "Room".to_owned(),
                icon_hash: None,
                reset_state: false,
            })
            .await
            .unwrap();
        let (epoch, held) = state
            .webxdc_room_payloads(&space, &channel)
            .await
            .unwrap()
            .expect("the room runs its app");
        assert_eq!((epoch, held.len()), (1, 0));

        let carried = r#"{"compacted":true}"#;
        state
            .webxdc_compact_room_by_ids(&space, &channel, carried.as_bytes().to_vec())
            .await
            .expect("the compaction publishes its state and pins the next epoch");

        let (epoch, held) = state
            .webxdc_room_payloads(&space, &channel)
            .await
            .unwrap()
            .expect("the room still runs its app");
        assert_eq!(epoch, 2);
        assert_eq!(held, vec![carried.to_owned()]);
    }

    /// An app room running `bundle`, set by the one account of `state`.
    async fn app_room(state: &DesktopState) -> (RoomId, RoomChannelId, String, String) {
        let space = serde_json::to_value(
            state
                .scoped_create_space("Stale Space".to_owned())
                .await
                .unwrap(),
        )
        .unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = state
            .scoped_create_app_channel(
                space.clone(),
                "app room".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap()
            .channel_id;
        set_app(state, &space, &channel, b"PK the first bundle").await;
        let (room_id, channel_id) =
            crate::state::webxdc::parse_setup_channel(&space, &channel).unwrap();
        (room_id, channel_id, space, channel)
    }

    async fn set_app(state: &DesktopState, space: &str, channel: &str, bundle: &[u8]) {
        state
            .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
                room_id: space,
                channel_id: channel,
                file_name: "room.xdc".to_owned(),
                bundle: bundle.to_vec(),
                name: "Room".to_owned(),
                icon_hash: None,
                reset_state: false,
            })
            .await
            .unwrap();
    }

    /// The exported state belongs to one pin. An upgrade before it is published, or between its
    /// publication and the new pin, keeps the upgraded room as it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_compaction_of_a_pin_no_longer_current_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        let (room_id, channel_id, space, channel) = app_room(&state).await;
        let pin = || {
            state
                .webxdc_pin_operation(room_id, channel_id)
                .unwrap()
                .unwrap()
        };
        let stale = |result: Result<String, DesktopStateError>| {
            matches!(
                result,
                Err(DesktopStateError::Webxdc("webxdc_compact_stale"))
            )
        };

        let exported_under = CompactionBasis(pin());
        set_app(&state, &space, &channel, b"PK the second bundle").await;
        let upgraded = pin();
        assert!(stale(
            state
                .webxdc_compact_room(room_id, channel_id, exported_under, b"{}".to_vec())
                .await
        ));
        assert_eq!(pin(), upgraded);

        let gate = std::sync::Arc::new(BeforePin::default());
        let compaction = BEFORE_PIN.scope(
            std::sync::Arc::clone(&gate),
            state.webxdc_compact_room(
                room_id,
                channel_id,
                CompactionBasis(upgraded),
                b"{}".to_vec(),
            ),
        );
        let replace = async {
            gate.entered.notified().await;
            set_app(&state, &space, &channel, b"PK the third bundle").await;
            gate.release.notify_one();
        };
        let (refused, ()) = tokio::join!(compaction, replace);
        assert!(stale(refused));
        let current = pin();
        assert_ne!(current, upgraded);

        state
            .webxdc_compact_room(
                room_id,
                channel_id,
                CompactionBasis(current),
                b"{}".to_vec(),
            )
            .await
            .expect("the current pin compacts");
    }

    /// A carried state over the carry cap is refused before anything is published.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_carried_state_over_the_cap_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let too_large =
            vec![b'x'; usize::try_from(hub_core::webxdc_records::APP_CARRY_MAX_BYTES).unwrap() + 1];
        let refused = state
            .scoped_send_app_state(&"00".repeat(32), &"00".repeat(32), too_large)
            .await;
        assert!(matches!(
            refused,
            Err(DesktopStateError::Scoped(
                crate::state::scoped_spaces::ScopedErrorKind::InvalidInput
            ))
        ));
    }
}
