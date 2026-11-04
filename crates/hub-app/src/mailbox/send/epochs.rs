//! Installed authority advances outer copies without changing frozen payloads or custody evidence.
use hub_core::mailbox::{
    copy::InnerKind,
    storage_types::client_send::{ClientSendRow, SendPhase},
};
use hub_store::mailbox::{MailboxError, MailboxResult, send_intent::SendKey};

pub(crate) fn refresh(
    store: &hub_store::Store,
    key: SendKey,
    now_ms: u64,
) -> MailboxResult<ClientSendRow> {
    let repo = store.mailbox();
    let intent = repo.load_send(key)?.ok_or(MailboxError::NotFound)?;
    let mut row = intent.row;
    if intent.inner.is_none()
        || row.phase == SendPhase::CANCEL_PENDING
        || row.inner_hash.is_none()
        || now_ms >= hub_store::mailbox::send_intent::send_deadline(&row)
        || super::work_state(&row)?.0 == super::Hard::Terminal
    {
        return Ok(row);
    }
    let own = key.kind == InnerKind::OWN_HISTORY;
    let ticket = if own {
        None
    } else {
        repo.load_ticket(key.account, row.peer)?
    };
    let current = if own {
        repo.current_control_image(key.account)?
    } else {
        None
    };
    let capabilities = ticket
        .as_ref()
        .map(|ticket| ticket.stores())
        .transpose()?
        .unwrap_or_default();
    if let Some(ticket) = &ticket {
        row = repo.retarget_unsaved_send(key, ticket, now_ms)?;
    }
    let destinations = row.destinations.clone();
    for encoded in destinations.as_slice() {
        let destination = encoded.decode()?;
        let before = destination.ticket.decode()?;
        let epoch = if own {
            current.as_ref().map(|owner| owner.row().epoch)
        } else {
            capabilities
                .iter()
                .find(|cap| cap.store_id == before.store_id)
                .map(|cap| cap.epoch)
        };
        if epoch.is_none_or(|epoch| epoch <= before.epoch) || destination.has_custody()? {
            continue;
        }
        let prepared = if own {
            repo.prepare_own_epoch_variant(key, row.generation, before.store_id, now_ms)?
        } else if let Some(ticket) = &ticket {
            repo.prepare_contact_epoch_variant(
                key,
                row.generation,
                ticket,
                before.store_id,
                now_ms,
            )?
        } else {
            None
        };
        if let Some(prepared) = prepared {
            row = repo.install_epoch_variant(prepared)?;
        }
    }
    Ok(row)
}

#[cfg(test)]
mod tests;
