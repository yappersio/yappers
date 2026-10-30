use super::*;

#[test]
fn reporting_two_full_books_converge_with_four_entry_flushes() {
    let (owner, member, room) = moderators();
    let at = now().unwrap();
    let mut ids = Vec::new();
    for nonce in 0..hub_store::reporting::MAX_RELAYED_ROOM_ENTRIES as u64 {
        let report = signed_report(&member, room, nonce, at);
        ids.push(report.report_id);
        for (account, state) in [
            (&owner, ReportDecision::DISMISSED),
            (&member, ReportDecision::RESOLVED),
        ] {
            account
                .app
                .store()
                .admit_private_report(&report, at, Ingress::Relayed)
                .unwrap();
            let status = signed_status(account, room, report.report_id, state, at);
            account
                .app
                .store()
                .merge_private_report_status(&status.decode().unwrap(), at)
                .unwrap();
        }
    }
    ids.sort_unstable();
    let (a, mut af) = WriterQueue::new_for_test();
    let (b, mut bf) = WriterQueue::new_for_test();
    access(&a, &owner, &member, room);
    access(&b, &member, &owner, room);
    let (mut inbound_a, mut inbound_b) = (0, 0);
    for page in ids.chunks(REPORT_OFFERS) {
        for (account, peer, queue) in [(&owner, &member, &a), (&member, &owner, &b)] {
            offer_changes(&account.app, room, peer.id, queue, Some(page.to_vec()), at).unwrap();
        }
        inbound_b += forward(&mut af, &member, &owner, room, &b, at);
        inbound_a += forward(&mut bf, &owner, &member, room, &a, at);
        for (account, peer, queue) in [(&owner, &member, &a), (&member, &owner, &b)] {
            offer_changes(&account.app, room, peer.id, queue, Some(vec![]), at).unwrap();
        }
        let mut settled = false;
        for _ in 0..16 {
            let ab = forward(&mut af, &member, &owner, room, &b, at);
            let ba = forward(&mut bf, &owner, &member, room, &a, at);
            inbound_b += ab;
            inbound_a += ba;
            if ab + ba == 0 {
                settled = true;
                break;
            }
        }
        assert!(settled);
    }
    // SESSION_FRAMES budgets five frames per offer page; the side that still wants spends all
    // five without a refill, the side whose wants a status already met spends four.
    let pages = ids.len() / REPORT_OFFERS;
    assert!(inbound_a >= 5 * pages, "only {inbound_a} frames exercised");
    assert!(inbound_b >= 4 * pages, "only {inbound_b} frames exercised");
    for id in ids {
        let read = |account: &Account| {
            account
                .app
                .store()
                .private_report_status(room, id)
                .unwrap()
                .unwrap()
        };
        assert_eq!(read(&owner), read(&member));
        assert_eq!(
            owner
                .app
                .store()
                .private_report_meta(room, id)
                .unwrap()
                .unwrap()
                .state,
            ReportState::Resolved
        );
    }
}
