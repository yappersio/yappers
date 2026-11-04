//! Independent signed senders share one finite local intake, reclaimed before later admissions.
use super::*;
use crate::mailbox::test_support::TestAccount;

fn request(template: &RequestPlain, seed: u8, marker: u8, created_at: u64) -> RequestPlain {
    let peer = TestAccount::new(seed);
    let mut request = template.clone();
    request.sender = peer.account();
    request.request_id = [marker; 16];
    request.created_at = created_at;
    request.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_value(&peer.certificate).unwrap();
    request.ext.author_manifest_id = Some(peer.manifest().manifest_id.into_bytes());
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = peer.device.device_id();
    ticket.issuer_generation = peer.device.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &peer
            .device
            .sign_mailbox_ticket(peer.account(), request.recipient, ticket)
            .unwrap(),
    )
    .unwrap();
    request.ext.mailbox.as_mut().unwrap().sender_bootstrap = CanonicalBytes::from_value(
        &peer
            .root
            .sign_mailbox_request_bootstrap(
                request
                    .mailbox()
                    .unwrap()
                    .sender_bootstrap
                    .decode()
                    .unwrap(),
            )
            .unwrap(),
    )
    .unwrap();
    peer.device.sign_mailbox_request(request).unwrap()
}

#[test]
fn global_intake_refuses_the_129th_live_row_then_expired_rows_release_capacity() {
    let (f, _, template) = super::super::super::tests::fixture();
    let account = f.local.account();
    for seed in 60..124 {
        for marker in [1, 2] {
            let request = request(&template, seed, marker, 1000);
            let prepared = f
                .store
                .mailbox()
                .prepare_live_request(account, &f.local.device, &request, 1100)
                .unwrap();
            assert_eq!(
                f.store
                    .mailbox()
                    .stage_live_request(prepared, true)
                    .unwrap(),
                LiveRequestStage::Staged
            );
        }
    }
    let first = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap();
    assert_eq!(first.events.len(), 64);
    let last = f
        .store
        .mailbox()
        .live_request_events(account, first.after, 64)
        .unwrap();
    assert_eq!(last.events.len(), 64);
    assert!(last.after.is_none());
    let extra = request(&template, 125, 3, 1000);
    let prepared = f
        .store
        .mailbox()
        .prepare_live_request(account, &f.local.device, &extra, 1100)
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepared, true)
            .unwrap(),
        LiveRequestStage::Refused
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    let now = 1000 + hub_crypto::mailbox::REQUEST_LIFETIME_MS;
    let fresh = request(&template, 125, 4, now);
    let prepared = f
        .store
        .mailbox()
        .prepare_live_request(account, &f.local.device, &fresh, now)
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepared, true)
            .unwrap(),
        LiveRequestStage::Staged
    );
    let after = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap();
    assert_eq!(after.events.len(), 1);
    assert!(after.after.is_none());
}
