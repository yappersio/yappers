//! F4: the ring holds of this account's other devices (`hub_core::ring_holds`).
//!
//! Each device signs its own holds as an account-core record; this reads the latest record of
//! each other device the account's current manifest lists as active, so a revoked or replaced
//! device's record holds nothing. Nothing here comes from the caller.

use hub_core::ids::AccountId;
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
    let records = reduction.domain().decoded.iter().filter_map(|op| {
        let DecodedDomainBody::RingHolds(holds) = op.body() else {
            return None;
        };
        let body = &op.operation().unsigned.id_body;
        Some((
            (body.author_device_id, body.author_device_generation),
            body.source_seq,
            holds,
        ))
    });
    crate::own_devices::latest_per_active_device(
        records,
        authority.manifest().id_body.active_devices.as_slice(),
        Some((own.device_id(), own.generation())),
    )
    .values()
    .filter_map(|(_, holds)| holds.hold(caller, now_ms))
    .max()
}
