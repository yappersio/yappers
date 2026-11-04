//! Kinds 5 and 6 share the existing authenticated account-core session, CPU lane and deadline.
//! Each direction spends at most a quarter of the negotiated session byte budget;
//! exact pages and cyclic cursors survive bounded sessions in the account database.

use super::{DocumentSyncSession, DocumentSyncSessionError, OwnedDocumentSyncSession};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    device_sync::{DeviceSyncBody, DeviceSyncRecord},
    mailbox::sync_types::{MailboxStatePage, MailboxSyncState},
    wire::{DeviceSyncRecordKind, DocumentKind},
};
use hub_crypto::mailbox::EnrollmentSigner;
use hub_net::mailbox_catalog::MailboxCatalog;
mod enrollment;
mod source;
use hub_store::mailbox::MailboxError;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) struct MailboxExchange {
    catalog: Arc<MailboxCatalog>,
    outgoing: Option<Snapshot>,
    enrollment_signer: EnrollmentSigner,
    proposals: Vec<hub_core::mailbox::bootstrap::SlotProposalBatch>,
    proposals_sent: u32,
    prefer_proposals: bool,
    allowance: u64,
    sent: u64,
    received: u64,
}
struct Snapshot {
    bytes: Vec<u8>,
    digest: [u8; 32],
    state_id: [u8; 32],
    start: u32,
    revision: u64,
    page_bytes: u32,
    count: u32,
    emitted: u32,
}

impl DocumentSyncSession {
    pub(in crate::sync) async fn prepare_mailbox_on_cpu(
        &mut self,
        catalog: Arc<MailboxCatalog>,
        signer: EnrollmentSigner,
    ) -> Result<Option<hub_core::ids::AccountId>, DocumentSyncSessionError> {
        self.run_on_cpu(move |core| {
            if core.descriptor.body.document_kind != DocumentKind::ACCOUNT_CORE {
                return Ok(None);
            }
            let allowance = core.budget.limits.max_session_bytes / 4;
            let page_bytes = core
                .budget
                .message_byte_cap()
                .saturating_sub(156)
                .min(240000)
                .min(allowance.saturating_sub(156) as usize) as u32;
            if page_bytes == 0 || allowance < 157 {
                return Ok(None);
            }
            let (state, outgoing) = source::prepare(core, page_bytes)?;
            let (proposals, mut changed) = enrollment::prepare(
                core,
                &catalog,
                &signer,
                state
                    .as_ref()
                    .map(|state| state.rosters.as_slice())
                    .unwrap_or(&[]),
            )?;
            let prefer_proposals = !proposals.is_empty()
                && core.app.store.mailbox().prefer_enrollment_turn(
                    core.context.account_id(),
                    core.context.peer_device_id(),
                )?;
            let mut exchange = MailboxExchange {
                catalog,
                outgoing,
                enrollment_signer: signer,
                proposals,
                proposals_sent: 0,
                prefer_proposals,
                allowance,
                sent: 0,
                received: 0,
            };
            if let Some((page, bytes)) = core
                .app
                .store
                .mailbox()
                .retained_sync_state(core.context.account_id(), core.context.peer_device_id())?
            {
                changed |= exchange.install_state(core, page, bytes)?;
            }
            core.mailbox = Some(exchange);
            Ok(changed.then_some(core.context.account_id()))
        })
        .await
    }

    pub(in crate::sync) async fn next_mailbox_record_on_cpu(
        &mut self,
    ) -> Result<Option<DeviceSyncRecord>, DocumentSyncSessionError> {
        self.run_on_cpu(|core| {
            let Some(mut exchange) = core.mailbox.take() else {
                return Ok(None);
            };
            let result = exchange.next_record(core);
            core.mailbox = Some(exchange);
            result
        })
        .await
    }

    pub(in crate::sync) async fn receive_mailbox_record_on_cpu(
        &mut self,
        record: DeviceSyncRecord,
    ) -> Result<bool, DocumentSyncSessionError> {
        self.run_on_cpu(move |core| {
            let Some(mut exchange) = core.mailbox.take() else {
                return Err(MailboxError::InvalidInput(
                    "mailbox state requires account-core session",
                )
                .into());
            };
            let result = exchange.receive_record(core, record);
            core.mailbox = Some(exchange);
            result
        })
        .await
    }
}

impl MailboxExchange {
    fn next_page(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
    ) -> Result<Option<MailboxStatePage>, DocumentSyncSessionError> {
        let Some(snapshot) = &mut self.outgoing else {
            return Ok(None);
        };
        let maximum = u64::from(snapshot.page_bytes) + 156;
        if snapshot.start + snapshot.emitted >= snapshot.count
            || self.sent + maximum > self.allowance
            || core.budget.transferred_bytes + maximum * 2 > core.budget.limits.max_session_bytes
        {
            return Ok(None);
        }
        let index = snapshot.start + snapshot.emitted;
        let start = index as usize * snapshot.page_bytes as usize;
        let end = (start + snapshot.page_bytes as usize).min(snapshot.bytes.len());
        let payload = snapshot
            .bytes
            .get(start..end)
            .ok_or(MailboxError::InvalidInput("mailbox sync cursor"))?;
        let page = MailboxStatePage {
            state_id: snapshot.state_id,
            publisher_revision: snapshot.revision,
            index,
            count: snapshot.count,
            total_bytes: snapshot.bytes.len() as u32,
            digest: snapshot.digest,
            payload: BoundedBytes::new(payload.to_vec())
                .map_err(|_| MailboxError::InvalidInput("mailbox sync page"))?,
            ext: Default::default(),
        };
        let size = wire_bytes(
            &DeviceSyncRecord::from_mailbox_state_page(&page).map_err(MailboxError::from)?,
        )?;
        if size > core.budget.message_byte_cap() || self.sent + size as u64 > self.allowance {
            return Ok(None);
        }
        core.budget.charge_bytes(size)?;
        self.sent += size as u64;
        snapshot.emitted += 1;
        Ok(Some(page))
    }

    fn receive(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
        page: MailboxStatePage,
    ) -> Result<bool, DocumentSyncSessionError> {
        let account = core.context.account_id();
        let peer = core.context.peer_device_id();
        let Some(bytes) = core
            .app
            .store
            .mailbox()
            .stage_sync_page(account, peer, &page)?
        else {
            return Ok(false);
        };
        self.install_state(core, page, bytes)
    }
    fn install_state(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
        page: MailboxStatePage,
        bytes: Vec<u8>,
    ) -> Result<bool, DocumentSyncSessionError> {
        let account = core.context.account_id();
        let peer = core.context.peer_device_id();
        let state: MailboxSyncState = match decode_canonical_body(&bytes) {
            Ok(state) => state,
            Err(CanonicalWireError::Unknown(_)) => {
                core.app
                    .store
                    .mailbox()
                    .retain_unsupported_sync(account, peer, page.digest)?;
                return Ok(false);
            }
            Err(_) => return self.reject_state(core, page.digest),
        };
        if state.publisher_revision != page.publisher_revision {
            return self.reject_state(core, page.digest);
        }
        let mut scoped = (*self.catalog).clone();
        for roster in state.rosters.as_slice() {
            scoped = scoped
                .with_account_roster(account, &roster.decode().map_err(MailboxError::from)?)
                .map_err(|_| MailboxError::PendingAuthority)?;
        }
        self.catalog = Arc::new(scoped);
        let prepared =
            match core
                .app
                .store
                .mailbox()
                .prepare_control_image(account, state, |store| {
                    self.catalog.pin(store).map(|pin| pin.service_key())
                }) {
                Ok(prepared) => prepared,
                // Independent local pins may be configured later. Retain exact state
                // without making optional mailbox setup a prerequisite for document sync.
                Err(
                    MailboxError::PendingAuthority
                    | MailboxError::StateChanged
                    | MailboxError::Capacity(_),
                ) => return Ok(false),
                Err(error @ MailboxError::Store(_)) => return Err(error.into()),
                Err(_) => return self.reject_state(core, page.digest),
            };
        core.revalidate_turn()?;
        let authority = core.app.validated_sync_frontier(&core.context)?;
        let before = core.app.store.mailbox().own_control_revision(account)?;
        match core
            .app
            .store
            .mailbox()
            .install_synced_control(prepared, &authority, peer, &page)
        {
            Ok(()) => Ok(core.app.store.mailbox().own_control_revision(account)? != before),
            Err(
                MailboxError::StateChanged
                | MailboxError::PendingAuthority
                | MailboxError::Capacity(_),
            ) => Ok(false),
            Err(error @ MailboxError::Store(_)) => Err(error.into()),
            Err(_) => self.reject_state(core, page.digest),
        }
    }
    fn reject_state(
        &self,
        core: &OwnedDocumentSyncSession,
        digest: [u8; 32],
    ) -> Result<bool, DocumentSyncSessionError> {
        core.app.store.mailbox().reject_sync_state(
            core.context.account_id(),
            core.context.peer_device_id(),
            digest,
        )?;
        Ok(false)
    }
}

fn wire_bytes(record: &DeviceSyncRecord) -> Result<usize, MailboxError> {
    let carrier = DeviceSyncBody::from_record(record)
        .map_err(|_| MailboxError::InvalidInput("mailbox sync carrier"))?;
    Ok(encode_canonical_body(&carrier)?.len() + hub_core::frame::FRAME_HEADER_LEN)
}
