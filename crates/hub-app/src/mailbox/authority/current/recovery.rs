//! Recovery shares the authenticated owner connection, original fetch allowance and frozen-page sender.
//! Current selectors supply only a CAS hint; complete locally validated state supplies every published byte.
use super::*;
use hub_core::{
    mailbox::{ids::StoreId, records::RecordKind},
    wire::Ed25519PublicKey,
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn turn(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &crate::mailbox::connections::SlotConnection,
    device: &Arc<DeviceKeyBundle>,
    service: StoreId,
    pin: Ed25519PublicKey,
    now: u64,
) -> Result<(bool, usize), AuthorityPublishError> {
    let account = opportunity.account();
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
            now,
        )
    })
    .await?;
    super::turn(store, resources, opportunity, connection, publication).await
}
