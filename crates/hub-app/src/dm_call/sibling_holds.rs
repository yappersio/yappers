//! F4: the ring holds of this account's other devices (`hub_core::ring_holds`).
//!
//! Each device signs its own holds as an account-core record; this reads the latest record of
//! each other device the account's current manifest lists as active, so a revoked or replaced
//! device's record holds nothing. Nothing here comes from the caller.

use std::collections::BTreeMap;

use hub_core::{
    ids::{AccountId, DeviceId},
    ring_holds::RingHolds,
};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::domain::DecodedDomainBody;

use crate::HubApp;

/// When the latest hold of `caller` among the active sibling devices of `account` (all but
/// `own`) ends, if one still does after `now_ms`.
pub(super) fn sibling_hold(
    app: &HubApp,
    account: AccountId,
    own: &DeviceKeyBundle,
    caller: AccountId,
    now_ms: u64,
) -> Option<u64> {
    let authority = app.current_manifest_authority(account).ok()?;
    let reduction = crate::account_view_publication::prepare_account_reduction_for_reading(
        app.store(),
        account,
        Some(&authority),
    )
    .ok()?;
    let active = authority.manifest().id_body.active_devices.as_slice();
    let mut latest = BTreeMap::<(DeviceId, u32), (u64, &RingHolds)>::new();
    for op in &reduction.domain().decoded {
        let DecodedDomainBody::RingHolds(holds) = op.body() else {
            continue;
        };
        let body = &op.operation().unsigned.id_body;
        let key = (body.author_device_id, body.author_device_generation);
        if key == (own.device_id(), own.generation())
            || !active
                .iter()
                .any(|device| (device.device_id, device.device_generation) == key)
        {
            continue;
        }
        if latest
            .get(&key)
            .is_none_or(|(seq, _)| *seq < body.source_seq)
        {
            latest.insert(key, (body.source_seq, holds));
        }
    }
    latest
        .values()
        .filter_map(|(_, holds)| holds.hold(caller, now_ms))
        .max()
}
