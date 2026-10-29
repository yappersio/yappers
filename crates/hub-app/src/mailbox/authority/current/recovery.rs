//! Recovery shares the authenticated owner connection, original fetch allowance and frozen-page sender.
//! Current selectors supply only a CAS hint; complete locally validated state supplies every published byte.
use super::*;
use hub_core::{
    mailbox::{error::ErrorCode, ids::StoreId, records::RecordKind},
    wire::Ed25519PublicKey,
};
use hub_net::protocols::mailbox::ClientError;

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
    let (db, key) = (Arc::clone(store), Arc::clone(device));
    let existing = blocking(resources, opportunity, move || {
        crate::mailbox::restore::current::existing(&db, account, &key, service)
    })
    .await?;
    let publication = if let Some(publication) = existing {
        publication
    } else {
        let mut id = [0; 16];
        OsEntropy.fill(&mut id).map_err(FetchError::from)?;
        let previous = match connection
            .current_owned_record(opportunity, id, RecordKind::RECOVERY)
            .await
        {
            Ok(reply) => {
                let head = reply.head.decode()?;
                if head.kind != RecordKind::RECOVERY {
                    return Err(FetchError::Identity.into());
                }
                Some(head)
            }
            Err(FetchError::Client(ClientError::Refused { code, .. }))
                if code == ErrorCode::NOT_FOUND =>
            {
                None
            }
            Err(error) => return Err(error.into()),
        };
        let (db, key) = (Arc::clone(store), Arc::clone(device));
        blocking(resources, opportunity, move || {
            crate::mailbox::restore::current::prepare(
                &db, account, &key, service, pin, previous, now,
            )
        })
        .await?
    };
    super::turn(store, resources, opportunity, connection, publication).await
}
