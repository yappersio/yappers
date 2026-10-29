//! Own proofs bind exact bytes, exporter, frame and current control, without contact authority.
use super::*;
use hub_core::bounded::BoundedBytes;
use hub_core::mailbox::{
    copy::{Copy, CopyHeader, SizeClass, Wake},
    ids::{CopyId, GrantId},
    requests::{Put, Status},
};

fn copy(grant: GrantId, wake: Wake, epoch: u32) -> CanonicalBytes<Copy, 278762> {
    CanonicalBytes::from_value(&Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([199; 32]),
            grant_id: grant,
            epoch,
            not_after: 999_999,
            wake,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [201; 32],
        ciphertext: BoundedBytes::new(vec![0; 1024]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

#[test]
fn own_put_and_status_bind_exporter_command_and_exact_copy() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let request: Put = prepared
        .own_put(
            &f.store,
            &f.local.device,
            &[202; 32],
            [203; 16],
            copy(GrantId::from_bytes([0; 16]), Wake::NONE, 1),
        )
        .unwrap();
    let key = prepared.roster.decode().unwrap().slots.as_slice()[0]
        .decode()
        .unwrap()
        .slot_key;
    let public = hub_core::wire::Ed25519PublicKey::from_bytes(key);
    verify_command(
        public,
        &[202; 32],
        &[203; 16],
        FrameKind::PUT.code(),
        &request.unsigned_bytes().unwrap(),
        request.signature,
    )
    .unwrap();
    assert!(
        verify_command(
            public,
            &[204; 32],
            &[203; 16],
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
            request.signature
        )
        .is_err()
    );
    let ids = [CopyId::from_bytes([205; 32]), CopyId::from_bytes([206; 32])];
    let status: Status = prepared
        .own_status(&f.store, &f.local.device, &[202; 32], [207; 16], &ids)
        .unwrap();
    assert!(status.grant_id.is_zero());
    verify_command(
        public,
        &[202; 32],
        &[207; 16],
        FrameKind::STATUS.code(),
        &status.unsigned_bytes().unwrap(),
        status.signature,
    )
    .unwrap();
    assert!(
        verify_command(
            public,
            &[202; 32],
            &[207; 16],
            FrameKind::PUT.code(),
            &status.unsigned_bytes().unwrap(),
            status.signature
        )
        .is_err()
    );
}

#[test]
fn contact_wake_epoch_identity_and_stale_control_cannot_use_own_proofs() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    for exact in [
        copy(GrantId::from_bytes([1; 16]), Wake::NONE, 1),
        copy(GrantId::from_bytes([0; 16]), Wake::MESSAGE, 1),
        copy(GrantId::from_bytes([0; 16]), Wake::NONE, 2),
    ] {
        assert!(
            prepared
                .own_put(&f.store, &f.local.device, &[202; 32], [203; 16], exact)
                .is_err()
        );
    }
    let id = CopyId::from_bytes([205; 32]);
    for ids in [
        vec![],
        vec![id, id],
        vec![CopyId::from_bytes([206; 32]), id],
    ] {
        assert!(
            prepared
                .own_status(&f.store, &f.local.device, &[202; 32], [207; 16], &ids)
                .is_err()
        );
    }
    assert!(
        prepared
            .own_status(&f.store, &f.sibling, &[202; 32], [207; 16], &[id])
            .is_err()
    );
    assert!(
        prepared
            .own_status(&f.store, &f.local.device, &[202; 32], [0; 16], &[id])
            .is_err()
    );
    install(&f, true, 2);
    assert!(
        prepared
            .own_status(&f.store, &f.local.device, &[202; 32], [207; 16], &[id])
            .is_err()
    );
}
