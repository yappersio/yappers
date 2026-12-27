//! Recovery shares the authenticated owner connection, original fetch allowance and frozen-page sender.
//! Current selectors supply only a CAS hint; complete locally validated state supplies every published byte.
use super::*;
use hub_core::{
    mailbox::{ids::StoreId, records::RecordKind},
    wire::Ed25519PublicKey,
};

type PendingSlot = (hub_core::ids::AccountId, StoreId);

fn first_pending(key: PendingSlot, pending: bool) -> bool {
    use std::{collections::VecDeque, sync::Mutex};

    static SLOTS: Mutex<VecDeque<PendingSlot>> = Mutex::new(VecDeque::new());
    let mut slots = SLOTS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(index) = slots.iter().position(|slot| *slot == key) {
        if !pending {
            slots.remove(index);
        }
        return false;
    }
    if pending {
        if slots.len() == 256 {
            slots.pop_front();
        }
        slots.push_back(key);
    }
    pending
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn turn(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &crate::mailbox::connections::SlotConnection,
    device: &Arc<DeviceKeyBundle>,
    service: StoreId,
    pin: Ed25519PublicKey,
    spaces: Option<Arc<hub_core::space_recovery::SpaceRecoveryDirectory>>,
    now: u64,
) -> Result<(bool, usize), AuthorityPublishError> {
    let account = opportunity.account();
    // A reader refuses a recovery record whose publisher slot is still pending (0.0.1 test
    // #80): a newly paired device publishes none until its slot is confirmed, and the copy
    // another device published stands meanwhile.
    let pending = own_slot_pending(store, account, device, service);
    let first = first_pending((account, service), pending);
    if pending {
        const MESSAGE: &str =
            "mailbox: no recovery record from this device while its slot is pending";
        if first {
            tracing::info!("{MESSAGE}");
        } else {
            tracing::debug!("{MESSAGE}");
        }
        return Ok((true, 0));
    }
    let (previous, current) = match candidate::plan(
        store,
        resources,
        opportunity,
        connection,
        device,
        service,
        RecordKind::RECOVERY,
    )
    .await?
    {
        candidate::Plan::Confirmed(pages) => return Ok((true, pages)),
        candidate::Plan::Pending(pages) => return Ok((false, pages)),
        candidate::Plan::Publish(input) => *input,
    };
    let (db, key) = (Arc::clone(store), Arc::clone(device));
    let publication = blocking(resources, opportunity, move || {
        crate::mailbox::restore::current::prepare(
            &db,
            account,
            &key,
            service,
            pin,
            current,
            previous.as_ref(),
            spaces.as_deref(),
            now,
        )
    })
    .await?;
    super::turn(store, resources, opportunity, connection, publication).await
}

/// Whether this device's slot in `service`'s roster is still pending.
fn own_slot_pending(
    store: &Store,
    account: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
) -> bool {
    let Ok(Some(control)) = store.mailbox().store_control(account, service) else {
        return false;
    };
    let Ok(roster) = control.roster.decode() else {
        return false;
    };
    let Ok(slot) = device.derive_mailbox_slot(service, roster.allocation) else {
        return false;
    };
    let Ok(id) = hub_crypto::mailbox::slot_id(slot.public_key(), service) else {
        return false;
    };
    roster
        .slots
        .as_slice()
        .iter()
        .filter_map(|entry| entry.decode().ok())
        .any(|entry| entry.slot == id && entry.pending)
}
