//! Policy and recovery support retain the same admitted account opportunity after selection.
use super::*;
#[expect(
    clippy::too_many_arguments,
    reason = "Shares the original account opportunity and current transport with policy/recovery publication."
)]
pub(super) async fn publish(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connections: &AccountMailboxConnections,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    catalog: &MailboxCatalog,
    service: hub_core::mailbox::ids::StoreId,
    spaces: Option<Arc<hub_core::space_recovery::SpaceRecoveryDirectory>>,
    now: u64,
    report: &mut AuthorityPublishReport,
) -> Result<(), AuthorityPublishError> {
    let connection = connections
        .connect_configured_slot(
            opportunity.deadline(),
            opportunity,
            endpoint,
            service,
            None,
            now,
            &mut OsEntropy,
        )
        .await?;
    let (enabled, pages) = policy::turn(
        store,
        resources,
        opportunity,
        &connection,
        device,
        service,
        now,
    )
    .await?;
    report.pages += pages;
    if enabled {
        let pin = catalog.pin(service).ok_or(FetchError::Identity)?;
        let (complete, pages) = recovery::turn(
            store,
            resources,
            opportunity,
            &connection,
            device,
            service,
            pin.service_key(),
            spaces,
            now,
        )
        .await?;
        report.recovered += usize::from(complete);
        report.pages += pages;
    }
    Ok(())
}
