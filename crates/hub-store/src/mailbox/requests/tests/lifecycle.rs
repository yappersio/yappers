//! Excess stranger work is rejected; original expiry returns staging capacity.

use super::*;
use crate::mailbox::quarantine::EvidencePool;

#[test]
fn request_pool_capacity_rejects_excess_without_pausing_contact_receive_and_expiry_releases_rows() {
    let (f, bootstrap, request) = fixture();
    let account = f.local.account();
    let server = Fixture::stores()[0];
    let mut deadline = 0;
    let mut excess = None;
    for id in 1..=65_u8 {
        let mut request = request.clone();
        request.request_id = [id; 16];
        let request = f.peer.device.sign_mailbox_request(request).unwrap();
        let copy = sealed(&bootstrap, &request);
        let header = copy.decode().unwrap().header.decode().unwrap();
        deadline = header.not_after;
        f.store
            .mailbox()
            .try_stage_control(account, server, &copy, 1100)
            .unwrap();
        if id == 65 {
            excess = Some(header.copy_id);
        }
    }
    let id = excess.unwrap();
    assert!(
        f.store
            .mailbox()
            .control_job(account, server, id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(account, server, id)
            .unwrap(),
        Some(AckDisposition::REJECTED)
    );
    assert!(
        f.store
            .mailbox()
            .plan_receive(account, server, &[CopyId::from_bytes([99; 32])])
            .unwrap()
            .can_get
    );
    let page = f
        .store
        .mailbox()
        .cleanup_receive_evidence(
            account,
            EvidencePool::Requests,
            deadline + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1,
            None,
        )
        .unwrap();
    assert_eq!(page.removed, 64);
    assert_eq!(page.issues, 0);
}

#[test]
fn rejected_expired_request_is_pruned_with_its_charges() {
    let (f, bootstrap, request) = fixture();
    let account = f.local.account();
    let server = Fixture::stores()[0];
    let copy = sealed(&bootstrap, &request);
    let header = copy.decode().unwrap().header.decode().unwrap();
    f.store
        .mailbox()
        .try_stage_control(account, server, &copy, 1100)
        .unwrap();
    f.store
        .mailbox()
        .expire_control(account, server, header.copy_id, header.not_after)
        .unwrap();
    let page = f
        .store
        .mailbox()
        .cleanup_receive_evidence(
            account,
            EvidencePool::Requests,
            header.not_after + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1,
            None,
        )
        .unwrap();
    assert_eq!(page.removed, 1);
    assert_eq!(page.issues, 0);
    assert!(
        f.store
            .mailbox()
            .control_job(account, server, header.copy_id)
            .unwrap()
            .is_none()
    );
}
