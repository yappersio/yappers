//! Largest known-shape request values retain the declared 4 KiB class boundary.
use super::*;
use crate::codec::{CanonicalBytes, OpaqueExtensions};
use crate::mailbox::{
    ids::{GrantId, StoreId},
    request::{RequestEntry, RequestPlainExtensions},
    ticket::StoreTicket,
};
fn ext() -> OpaqueExtensions {
    let mut result = OpaqueExtensions::default();
    result.unknown.push(2, vec![7; 61]);
    result
}
pub(super) fn request() -> RequestPlain {
    let mut result = super::request();
    result.name = BoundedBytes::new(vec![b'N'; 128]).unwrap();
    result.greeting = BoundedBytes::new(vec![b'G'; 512]).unwrap();
    result.created_at = u64::MAX;
    let mut cert = result.mailbox().unwrap().certificate.decode().unwrap();
    cert.device_generation = u32::MAX;
    cert.ext = ext();
    result.ext.mailbox.as_mut().unwrap().certificate = CanonicalBytes::from_value(&cert).unwrap();
    let mut ticket = result.mailbox().unwrap().reply_ticket.decode().unwrap();
    let template: StoreTicket = ticket.stores.as_slice().first().unwrap().decode().unwrap();
    ticket.stores = BoundedVec::new(
        (1..=2)
            .map(|id| {
                let mut item = template.clone();
                item.store_id = StoreId::from_bytes([id; 16]);
                item.grant_id = GrantId::from_bytes([id; 16]);
                item.grant_revision = u32::MAX;
                item.epoch = u32::MAX;
                item.retention_seconds = u32::MAX;
                item.ext = ext();
                CanonicalBytes::from_value(&item).unwrap()
            })
            .collect(),
    )
    .unwrap();
    ticket.issuer_generation = u32::MAX;
    ticket.ext = crate::mailbox::ticket::ContactTicketExtensions {
        unknown: ext().unknown,
        ..Default::default()
    };
    result.ext.mailbox.as_mut().unwrap().reply_ticket =
        CanonicalBytes::from_value(&ticket).unwrap();
    let mut bootstrap = result.mailbox().unwrap().sender_bootstrap.decode().unwrap();
    bootstrap.epoch = u32::MAX;
    bootstrap.entries = BoundedVec::new(
        (1..=2)
            .map(|id| {
                CanonicalBytes::from_value(&RequestEntry {
                    store_id: StoreId::from_bytes([id; 16]),
                    entry_id: [id; 16],
                    ext: ext(),
                })
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    bootstrap.ext.unknown = ext().unknown;
    result.ext.mailbox.as_mut().unwrap().sender_bootstrap =
        CanonicalBytes::from_value(&bootstrap).unwrap();
    let mut locator = result.mailbox().unwrap().authority.decode().unwrap();
    let template = locator.routes.as_slice().first().unwrap().decode().unwrap();
    locator.routes = BoundedVec::new(
        (1..=2)
            .map(|id| {
                let mut route = template.clone();
                let mut intro = route.store.decode().unwrap();
                intro.store_id = StoreId::from_bytes([id; 16]);
                intro.relay_hint = BoundedBytes::new(vec![b'R'; 256]).unwrap();
                intro.expires_at = u64::MAX;
                intro.ext = ext();
                route.store = CanonicalBytes::from_value(&intro).unwrap();
                route.ext = ext();
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    locator.ext = ext();
    result.ext.mailbox.as_mut().unwrap().authority = CanonicalBytes::from_value(&locator).unwrap();
    result.ext = RequestPlainExtensions {
        author_manifest_id: Some([9; 32]),
        mailbox: result.ext.mailbox.take(),
        ..Default::default()
    };
    result.ext.unknown.push(2, vec![8; 27]);
    result
}
