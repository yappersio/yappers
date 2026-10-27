//! Joiner-only protocol work consumes public approval and contains no root authority.
use super::*;

/// Runs only public credential replay, device activation, reads and owned Put.
pub(super) async fn joiner_only(
    device: &DeviceKeyBundle,
    approval: &Approval,
    sessions: &[MailboxSession],
    contacts: &[(MailboxSession, Put)],
    now: u64,
) {
    hub_crypto::mailbox_next::verify_certificate(approval.account, &approval.certificate).unwrap();
    let activation = device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: approval.account,
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: approval.authorization,
                // Opaque installed-bundle commitment, already checked by the application installer.
                bootstrap_hash: PairingBootstrapHash::from_bytes([5; 32]),
                ext: Default::default(),
            },
            GovernanceRefs::new(vec![approval.authorization]).unwrap(),
            1,
        )
        .unwrap();
    let activation = CanonicalBytes::<ActivationEnvelope, 2048>::from_value(&activation).unwrap();
    for (index, (session, roster)) in sessions.iter().zip(&approval.rosters).enumerate() {
        let foreign = AllocationId::from_bytes([199; 32]);
        let foreign_key = device
            .derive_mailbox_slot(roster.store_id, foreign)
            .unwrap();
        let mut wrong = Auth {
            role: AuthRole::SLOT,
            allocation: foreign,
            slot: hub_crypto::mailbox_next::slot_id(foreign_key.public_key(), roster.store_id)
                .unwrap(),
            activation: Some(activation.clone()),
            signature: zero(),
            ext: Default::default(),
        };
        wrong.signature = foreign_key
            .sign_command(
                session.binding().exporter(),
                &[29; 16],
                FrameKind::AUTH.code(),
                &wrong.unsigned_bytes().unwrap(),
            )
            .unwrap();
        assert!(matches!(
            session.authenticate([29; 16], &wrong).await,
            Err(ClientError::Refused { .. })
        ));
        let key = device
            .derive_mailbox_slot(roster.store_id, roster.allocation)
            .unwrap();
        let slot = hub_crypto::mailbox_next::slot_id(key.public_key(), roster.store_id).unwrap();
        let mut auth = Auth {
            role: AuthRole::SLOT,
            allocation: roster.allocation,
            slot,
            activation: Some(activation.clone()),
            signature: zero(),
            ext: Default::default(),
        };
        auth.signature = key
            .sign_command(
                session.binding().exporter(),
                &[30; 16],
                FrameKind::AUTH.code(),
                &auth.unsigned_bytes().unwrap(),
            )
            .unwrap();
        assert!(matches!(
            session.authenticate([30; 16], &auth).await,
            Err(ClientError::Refused {
                code: hub_core::mailbox_next::error::ErrorCode::AUTH_FAILED,
                ..
            })
        ));
        let kind = if index == 0 {
            FrameKind::ALLOCATE
        } else {
            FrameKind::SLOT_SET
        };
        let mut publish = ControlMutation {
            roster: CanonicalBytes::from_value(roster).unwrap(),
            actor_slot: slot,
            activation: Some(activation.clone()),
            signature: zero(),
            ext: Default::default(),
        };
        publish.signature = key
            .sign_command(
                session.binding().exporter(),
                &[31; 16],
                kind.code(),
                &publish.unsigned_bytes().unwrap(),
            )
            .unwrap();
        let reply: ControlReply = call(session, kind, 31, &publish).await;
        assert_eq!(reply.state, ControlState::APPLIED);
        auth.signature = key
            .sign_command(
                session.binding().exporter(),
                &[32; 16],
                FrameKind::AUTH.code(),
                &auth.unsigned_bytes().unwrap(),
            )
            .unwrap();
        let reader = session.authenticate([32; 16], &auth).await.unwrap();
        reader
            .pending(
                [33; 16],
                &Pending {
                    after_seq: 0,
                    limit: 64,
                    ext: Default::default(),
                },
            )
            .await
            .unwrap();
        // A separately prepared contact sender requires no root or old owner
        // device online. Its copy exercises a positive Pending/Get after ACT.
        let (contact, request) = contacts.get(index).unwrap();
        let accepted: PutReply = call(contact, FrameKind::PUT, 37, request).await;
        assert_eq!(accepted.state, PutState::COMMITTED);
        let pending = reader
            .pending(
                [38; 16],
                &Pending {
                    after_seq: 0,
                    limit: 64,
                    ext: Default::default(),
                },
            )
            .await
            .unwrap();
        assert!(pending.items.as_slice().iter().any(|item| {
            item.decode().unwrap().header.decode().unwrap().copy_id == CopyId::from_bytes([45; 32])
        }));
        let got = reader
            .get(
                [39; 16],
                &Get {
                    ids: BoundedVec::new(vec![CopyId::from_bytes([45; 32])]).unwrap(),
                    byte_budget: 8192,
                    ext: Default::default(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            got.into_iter().next().unwrap().unwrap().state,
            GetState::BODY
        );
        let copy = Copy {
            header: CanonicalBytes::from_value(&CopyHeader {
                copy_id: CopyId::from_bytes([44; 32]),
                grant_id: GrantId::from_bytes([0; 16]),
                epoch: roster.epoch,
                not_after: now + 600_000,
                wake: Wake::NONE,
                size_class: SizeClass::KIB_4,
                ext: Default::default(),
            })
            .unwrap(),
            enc: [5; 32],
            ciphertext: BoundedBytes::new(vec![44; ciphertext_size(SizeClass::KIB_4).unwrap()])
                .unwrap(),
            ext: Default::default(),
        };
        let mut put = Put {
            copy: CanonicalBytes::from_value(&copy).unwrap(),
            signature: zero(),
            ext: Default::default(),
        };
        put.signature = key
            .sign_command(
                session.binding().exporter(),
                &[34; 16],
                FrameKind::PUT.code(),
                &put.unsigned_bytes().unwrap(),
            )
            .unwrap();
        assert_eq!(
            reader.put([34; 16], &put).await.unwrap().state,
            PutState::COMMITTED
        );
        let got = reader
            .get(
                [35; 16],
                &Get {
                    ids: BoundedVec::new(vec![CopyId::from_bytes([44; 32])]).unwrap(),
                    byte_budget: 8192,
                    ext: Default::default(),
                },
            )
            .await
            .unwrap();
        let got = got.into_iter().next().unwrap().unwrap();
        // The submitting device already holds its own Inner durably; own Put
        // settles its own bit rather than making it download the same copy.
        assert_eq!(got.state, GetState::GONE);
    }
}
