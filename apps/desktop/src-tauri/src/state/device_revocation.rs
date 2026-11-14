//! Current local device authority, derived from fresh validated root governance.
//! No account deletion, persisted notice, or inference from a network error.
use serde::{Deserialize, Serialize};

use super::{DesktopState, DesktopStateError, NetworkOperationContext, encode_id};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalDeviceBinding {
    pub account_id: String,
    pub local_device_id: String,
    pub local_device_generation: u32,
    /// Decimal strings preserve the whole native u64 domain in JavaScript.
    pub session_id: String,
    pub network_generation: String,
}
impl LocalDeviceBinding {
    pub(super) fn from_context(context: NetworkOperationContext) -> Self {
        Self {
            account_id: encode_id(context.identity.account_id().as_bytes()),
            local_device_id: encode_id(context.identity.device_id().as_bytes()),
            local_device_generation: context.identity.device_generation(),
            session_id: context.session_id.to_string(),
            network_generation: context.network_generation.to_string(),
        }
    }
    fn same_device_session(&self, other: &Self) -> bool {
        self.account_id == other.account_id
            && self.local_device_id == other.local_device_id
            && self.local_device_generation == other.local_device_generation
            && self.session_id == other.session_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentDeviceRevocationResponse {
    #[serde(flatten)]
    pub binding: LocalDeviceBinding,
    pub revoked: bool,
    pub reason: Option<&'static str>,
}

fn exact_revoked(devices: &hub_app::AccountDeviceList, context: NetworkOperationContext) -> bool {
    devices.account_id == context.identity.account_id()
        && devices.devices.iter().any(|device| {
            device.is_local
                && device.device_id == context.identity.device_id()
                && device.device_generation == context.identity.device_generation()
                && device.status == hub_app::DeviceAuthorityStatus::Revoked
        })
}

impl DesktopState {
    pub async fn current_device_revocation(
        &self,
    ) -> Result<CurrentDeviceRevocationResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let _operation = self.operations.write().await;
        self.device_revocation_at(context)
    }

    /// Allows "Set up this device again" only while this exact device is revoked. The reset
    /// moves the data folder aside; on a device that is still active it would throw away a
    /// working account, so it is refused.
    pub async fn confirm_revoked_device_reset(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let status = self.current_device_revocation().await?;
        if !status.revoked {
            return Err(DesktopStateError::DeviceNotRevoked);
        }
        Ok(())
    }

    pub(super) fn device_revocation_at(
        &self,
        context: NetworkOperationContext,
    ) -> Result<CurrentDeviceRevocationResponse, DesktopStateError> {
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let devices = self
            .app
            .devices()
            .list_readonly()
            .map_err(|_| DesktopStateError::DeviceProjection)?;
        // A store/in-memory identity mismatch is unavailable, not proof of any cause.
        if devices.account_id != context.identity.account_id()
            || !devices.devices.iter().any(|device| {
                device.is_local
                    && device.device_id == context.identity.device_id()
                    && device.device_generation == context.identity.device_generation()
            })
        {
            return Err(DesktopStateError::DeviceProjection);
        }
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let revoked = exact_revoked(&devices, context);
        Ok(CurrentDeviceRevocationResponse {
            binding: LocalDeviceBinding::from_context(context),
            revoked,
            reason: revoked.then_some("device_revoked"),
        })
    }

    pub(super) fn publish_device_revocation(&self, context: NetworkOperationContext) {
        let Ok(status) = self.device_revocation_at(context) else {
            return;
        };
        let Ok(mut previous) = self.device_revocation_notice.lock() else {
            return;
        };
        if !self.network_operation_is_current(context) {
            return;
        }
        if !status.revoked {
            *previous = None;
            return;
        }
        if previous
            .as_ref()
            .is_some_and(|old| old.same_device_session(&status.binding))
        {
            return;
        }
        *previous = Some(status.binding.clone());
        let _ = self.device_revocation_events.send(status);
    }

    pub(crate) fn subscribe_device_revocation(
        &self,
    ) -> tokio::sync::broadcast::Receiver<CurrentDeviceRevocationResponse> {
        self.device_revocation_events.subscribe()
    }
}

#[cfg(test)]
mod tests;
