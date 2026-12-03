//! Indexed release preserves pinned records, frees dead candidates, and finishes page cleanup.
use super::resolution::candidate;
use super::*;
use hub_core::mailbox::storage_types::client_restore::ClientPublicationReference;
#[test]
fn replaced_confirmations_are_bounded_and_a_live_candidate_is_retained() {
    let (f, owner) = setup();
    let account = f.local.account();
    let revision = u64::from(f.local.manifest().id_body.generation);
    let pages = vec![vec![7; 100]; 65];
    let mut previous = None;
    let mut jobs = Vec::new();
    for index in 100..113 {
        let row = f
            .store
            .mailbox()
            .persist_authority_candidate(
                candidate(&owner, &pages, index),
                &f.local.authority,
                revision,
                true,
                previous.as_ref(),
                [77; 32],
            )
            .unwrap();
        jobs.push(row.job());
        previous = Some(row);
        f.store
            .mailbox()
            .release_publications(
                account,
                f.local.device.device_id(),
                1,
                owner.store(),
                RecordKind::ACCOUNT_AUTHORITY,
            )
            .unwrap();
    }
    for _ in 0..4 {
        f.store
            .mailbox()
            .release_publications(
                account,
                f.local.device.device_id(),
                1,
                owner.store(),
                RecordKind::ACCOUNT_AUTHORITY,
            )
            .unwrap();
    }
    for job in &jobs[..jobs.len() - 1] {
        assert!(
            f.store
                .mailbox()
                .durable_publication(account, *job)
                .unwrap()
                .is_none()
        );
        assert!(
            f.store
                .mailbox()
                .record_progress(account, *job)
                .unwrap()
                .is_none()
        );
    }
    let live = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 114),
            &f.local.authority,
            revision,
            false,
            previous.as_ref(),
            [77; 32],
        )
        .unwrap();
    f.store
        .mailbox()
        .release_publications(
            account,
            f.local.device.device_id(),
            1,
            owner.store(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, live.job())
            .unwrap()
            .is_some()
    );
}
#[test]
fn a_referenced_record_is_released_only_after_its_last_pin_and_own_selection_are_gone() {
    let (f, owner) = setup();
    let account = f.local.account();
    let revision = u64::from(f.local.manifest().id_body.generation);
    let pages = vec![vec![7; 100]];
    let first = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 115),
            &f.local.authority,
            revision,
            true,
            None,
            [77; 32],
        )
        .unwrap();
    let anchor = publication_job(
        account,
        f.local.device.device_id(),
        1,
        owner.store(),
        RecordKind::ACCOUNT_AUTHORITY,
    );
    let reference_key = super::super::resolution::reference_key(
        account,
        anchor,
        Some(first.head().decode().unwrap().record_id),
    );
    let pin = |pins| {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        let mut reference: ClientPublicationReference = decode_canonical_body(
            tx.open_table(schema::MAILBOX_RESTORE_JOBS)
                .unwrap()
                .get(reference_key.as_slice())
                .unwrap()
                .unwrap()
                .value(),
        )
        .unwrap();
        reference.ext.pins = pins;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &reference_key,
            &encode_canonical_body(&reference).unwrap(),
        )
        .unwrap();
        tx.commit().unwrap();
    };
    pin(Some(1));
    f.store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 116),
            &f.local.authority,
            revision,
            true,
            Some(&first),
            [77; 32],
        )
        .unwrap();
    f.store
        .mailbox()
        .release_publications(
            account,
            f.local.device.device_id(),
            1,
            owner.store(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, first.job())
            .unwrap()
            .is_some()
    );
    pin(None);
    f.store
        .mailbox()
        .release_publications(
            account,
            f.local.device.device_id(),
            1,
            owner.store(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, first.job())
            .unwrap()
            .is_none()
    );
}

#[test]
fn referenced_peer_records_survive_expiry_and_consumed_pages_release_in_64_page_turns() {
    let (f, _) = setup();
    let account = f.local.account();
    let repo = f.store.mailbox();
    let pages = vec![vec![41; 100]; 65];
    let job = [191; 16];
    repo.begin_record_download(
        account,
        f.peer.account(),
        Fixture::stores()[0],
        job,
        head(&pages),
        true,
        1000,
    )
    .unwrap();
    for (index, page) in pages.iter().enumerate() {
        repo.stage_record_page(account, job, index as u32, page, 1000)
            .unwrap();
    }
    repo.complete_record_download(account, job).unwrap();
    let change = |previous, next| {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        crate::mailbox::restore::retention::change_reference(&tx, account, previous, next).unwrap();
        tx.commit().unwrap();
    };
    change(None, Some(job));
    change(None, Some(job));
    assert!(
        repo.cleanup_record_downloads(account, 1000 + 2 * 86_400_000, Default::default())
            .unwrap()
            .next
            .is_none()
    );
    assert!(matches!(
        repo.discard_record_turn(account, job),
        Err(MailboxError::PendingAuthority)
    ));
    change(Some(job), None);
    assert_eq!(
        repo.record_progress(account, job)
            .unwrap()
            .unwrap()
            .row()
            .ext
            .references,
        Some(1)
    );
    change(Some(job), None);
    let first = repo
        .cleanup_record_downloads(account, 1001, Default::default())
        .unwrap();
    assert_eq!((first.scanned, first.issues), (1, 0));
    assert!(repo.staged_record_page(account, job, 0).is_err());
    assert_eq!(
        repo.staged_record_page(account, job, 64).unwrap(),
        pages[64]
    );
    assert!(matches!(
        repo.retain_record_unknown(account, job),
        Err(MailboxError::StateChanged)
    ));
    repo.cleanup_record_downloads(account, 1001, first.next.unwrap())
        .unwrap();
    assert!(repo.record_progress(account, job).unwrap().is_none());
}

/// Never-brick R12: a damaged job row is deleted with its pages by the cleanup sweep one day
/// after the sweep first found it, instead of being kept (and charged) for good.
#[test]
fn an_undecodable_job_row_and_its_pages_are_deleted() {
    let f = Fixture::new();
    let account = f.local.account();
    let repo = f.store.mailbox();
    let pages = vec![vec![42; 100]; 70];
    let job = [192; 16];
    repo.begin_record_download(
        account,
        f.peer.account(),
        Fixture::stores()[0],
        job,
        head(&pages),
        true,
        1000,
    )
    .unwrap();
    for (index, page) in pages.iter().enumerate() {
        repo.stage_record_page(account, job, index as u32, page, 1000)
            .unwrap();
    }
    // Damage the job row in place, keeping its charged length.
    {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        {
            let mut table = tx
                .open_table(crate::mailbox::schema::MAILBOX_RESTORE_JOBS)
                .unwrap();
            let key = super::super::super::job_key(account, job);
            let length = table.get(key.as_slice()).unwrap().unwrap().value().len();
            table
                .insert(key.as_slice(), vec![0xff; length].as_slice())
                .unwrap();
        }
        tx.commit().unwrap();
    }
    let sweep = |now: u64| {
        let mut cursor = Default::default();
        for _ in 0..4 {
            let page = repo.cleanup_record_downloads(account, now, cursor).unwrap();
            match page.next {
                Some(next) => cursor = next,
                None => break,
            }
        }
    };
    sweep(1001);
    sweep(1001 + 86_400_000 - 1);
    let page_held = |index: u32| {
        let read = f.store.database().begin_read().unwrap();
        let table = read
            .open_table(crate::mailbox::schema::MAILBOX_RESTORE_PAGES)
            .unwrap();
        table
            .get(super::super::super::page_key(account, job, index).as_slice())
            .unwrap()
            .is_some()
    };
    assert!(page_held(0), "kept for a day after it was found");
    sweep(1001 + 86_400_000);
    assert!(!page_held(0));
    assert!(!page_held(69));
    let read = f.store.database().begin_read().unwrap();
    let table = read
        .open_table(crate::mailbox::schema::MAILBOX_RESTORE_JOBS)
        .unwrap();
    assert!(
        table
            .get(super::super::super::job_key(account, job).as_slice())
            .unwrap()
            .is_none()
    );
}
