#![no_main]
mod bounded;
use hub_core::{
    account_backup_buddy::{
        BackupBuddyRequest, BackupBuddyResponse, BackupFileChunk, BackupRetrieveUnsigned,
        BackupTrustUnsigned, SignedBackupRetrieve, SignedBackupTrust,
    },
    codec::decode_canonical_body,
    frame::decode_frame,
    wire::{BackupBuddyOutcome, BackupBuddyRequestKind},
};
// The backup-buddy exchange (hub-app `account_backup_buddies::protocol`): the MEET, OFFER and
// RETRIEVE request a responder reads before anything else, the response and the file chunks
// that follow, and the nested trust and retrieve statements.
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<BackupBuddyRequest>(bytes);
    bounded::body::<BackupBuddyResponse>(bytes);
    bounded::body::<BackupFileChunk>(bytes);
    bounded::body::<BackupTrustUnsigned>(bytes);
    bounded::body::<SignedBackupTrust>(bytes);
    bounded::body::<BackupRetrieveUnsigned>(bytes);
    bounded::body::<SignedBackupRetrieve>(bytes);
    for body in [
        Some(bytes),
        decode_frame(bytes).ok().map(|frame| frame.body),
    ]
    .into_iter()
    .flatten()
    {
        // What the responder's `answer` takes for granted of an accepted request.
        if let Ok(request) = decode_canonical_body::<BackupBuddyRequest>(body) {
            match request.kind {
                BackupBuddyRequestKind::RETRIEVE => {
                    let retrieve = request
                        .retrieve
                        .as_ref()
                        .expect("RETRIEVE carries its request");
                    assert!(request.trust.is_none() && request.file_len == 0);
                    assert_eq!(retrieve.unsigned.nonce, request.nonce);
                }
                BackupBuddyRequestKind::MEET | BackupBuddyRequestKind::OFFER => {
                    assert!(request.trust.is_some() && request.retrieve.is_none());
                    assert_eq!(
                        request.file_len == 0,
                        request.kind == BackupBuddyRequestKind::MEET
                    );
                }
                other => panic!("an unknown request kind was accepted: {other:?}"),
            }
        }
        if let Ok(response) = decode_canonical_body::<BackupBuddyResponse>(body) {
            assert!(response.file_len == 0 || response.held.is_some());
            assert!(
                response.outcome == BackupBuddyOutcome::OK
                    || (response.held.is_none() && response.file_len == 0)
            );
        }
    }
}));
