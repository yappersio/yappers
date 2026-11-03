//! Real signed current authority publication and scripted no-socket page responses.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    hub_card::HubCardUnsigned,
    mailbox::{
        authority::{AuthorityLocator, GovernancePage},
        ids::{SlotId, StoreId},
        records::RecordHead,
        replies::RecordGetReply,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use hub_crypto::mailbox::{MailboxSigningKey, record_digest};
use hub_net::protocols::mailbox::ClientError;
use hub_store::mailbox::test_support::{owner_image, owner_publication_image, owner_service};

pub(crate) struct Source {
    pub(crate) id: StoreId,
    pub(crate) pin: Ed25519PublicKey,
    pub(crate) head: CanonicalBytes<RecordHead, 296>,
    pub(crate) pages: Vec<Vec<u8>>,
    pub(crate) calls: Mutex<Vec<(Option<[u8; 32]>, u32)>>,
    pub(crate) fail: bool,
    pub(crate) retry_later: usize,
    pub(crate) delay: std::time::Duration,
    pub(crate) change_latest: bool,
    pub(crate) unknown_head: bool,
}
impl Source {
    pub(crate) fn plain(id: u8, kind: RecordKind, count: u32) -> Self {
        let pages = (0..count)
            .map(|index| vec![index as u8 + 1; 10])
            .collect::<Vec<_>>();
        let head = RecordHead {
            kind,
            revision: 1,
            record_id: [7; 32],
            page_count: count,
            total_bytes: count * 10,
            digest: record_digest(pages.iter().map(Vec::as_slice)).unwrap(),
            plaintext_hash: [8; 32],
            publisher_slot: SlotId::from_bytes([9; 16]),
            expected_current: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        Self {
            id: StoreId::from_bytes([id; 16]),
            pin: owner_service().public_key(),
            head: CanonicalBytes::from_value(&head).unwrap(),
            pages,
            calls: Mutex::new(Vec::new()),
            fail: false,
            retry_later: 0,
            delay: std::time::Duration::ZERO,
            change_latest: false,
            unknown_head: false,
        }
    }
}
impl RecordSource for Source {
    type Reply = ExactReply;
    fn store(&self) -> StoreId {
        self.id
    }
    fn service_key(&self) -> Ed25519PublicKey {
        self.pin
    }
    async fn fetch(
        &self,
        id: [u8; 16],
        _kind: RecordKind,
        record: Option<[u8; 32]>,
        index: u32,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let mut calls = self.calls.lock().unwrap();
        calls.push((record, index));
        if self.fail {
            return Err(ClientError::Timeout);
        }
        if calls.len() <= self.retry_later {
            return Err(ClientError::Refused {
                code: hub_core::mailbox::error::ErrorCode::RETRY_LATER,
                retry_after_ms: 1000,
                current_revision: 0,
                unsupported_kind: hub_core::mailbox::ops::FrameKind::NONE,
            });
        }
        let mut head = self.head.clone();
        if self.change_latest && record.is_none() && calls.len() > 1 {
            let mut changed = head.decode().unwrap();
            changed.revision += 1;
            changed.record_id = [99; 32];
            head = CanonicalBytes::from_value(&changed).unwrap();
        }
        if self.unknown_head {
            let mut bytes = head.as_bytes().to_vec();
            bytes.extend_from_slice(&[3, 3, 1, 7]);
            head = CanonicalBytes::from_bytes_preserving_unknown(bytes).unwrap();
        }
        let reply = RecordGetReply {
            head,
            page_index: index,
            page: BoundedBytes::new(self.pages[index as usize].clone()).unwrap(),
            ext: Default::default(),
        };
        let payload = if self.unknown_head {
            // The serializer emits the final empty ext marker; standalone canonical
            // bodies omit that byte. The nested future head stays byte-identical.
            let mut bytes = postcard::to_allocvec(&reply).unwrap();
            assert_eq!(bytes.pop(), Some(0));
            bytes
        } else {
            hub_core::codec::encode_canonical_body(&reply).unwrap()
        };
        let frame = hub_core::mailbox::ops::MailboxFrame {
            kind: hub_core::mailbox::ops::FrameKind::RECORD_GET_REPLY,
            request_id: id,
            payload: BoundedBytes::new(payload).unwrap(),
            ext: Default::default(),
        };
        let bytes = hub_core::codec::encode_canonical_body(&frame).unwrap();
        let actual = bytes.len() + hub_core::frame::FRAME_HEADER_LEN;
        if actual > wire_bytes {
            return Err(ClientError::UnexpectedReply);
        }
        Ok(ExactReply {
            frames: vec![
                hub_core::mailbox::ops::MailboxFrame::decode_with_payload_status(&bytes).unwrap(),
            ],
            wire: actual,
        })
    }
}
pub(crate) struct ExactReply {
    frames: Vec<hub_core::mailbox::frame_decode::DecodedMailboxFrame>,
    wire: usize,
}
impl RecordReply for ExactReply {
    fn frames(&self) -> &[hub_core::mailbox::frame_decode::DecodedMailboxFrame] {
        &self.frames
    }
    fn wire_bytes(&self) -> usize {
        self.wire
    }
}
pub(crate) fn recovery(account: AccountId, resume: Option<[u8; 16]>) -> AcquisitionRequest {
    AcquisitionRequest {
        account,
        peer: account,
        attempt: [9; 16],
        resume,
        family: AcquisitionFamily::Recovery {
            record_id: Some([7; 32]),
        },
        mode: AcquisitionMode::ExplicitRecovery([9; 16]),
    }
}
pub(crate) fn latest(
    account: AccountId,
    peer: AccountId,
    locator: AuthorityLocator,
    resume: Option<[u8; 16]>,
) -> AcquisitionRequest {
    AcquisitionRequest {
        account,
        peer,
        attempt: [9; 16],
        resume,
        family: AcquisitionFamily::LatestAuthority(locator),
        mode: AcquisitionMode::Automatic,
    }
}
pub(crate) fn publication(f: &Fixture) -> (Source, AuthorityLocator) {
    publication_at(f, 0)
}
pub(crate) fn publication_at(f: &Fixture, source_index: usize) -> (Source, AuthorityLocator) {
    use crate::mailbox::authority::{AuthorityPublication, prepare_authority_publication};
    let store = Fixture::stores()[source_index];
    let locator = owner_image(f, 1, 1, 1).own_authority.decode().unwrap();
    let manifest = f.local.manifest();
    let card = f
        .local
        .device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: f.local.account(),
            rotation_epoch: 1,
            signer_device_id: f.local.device.device_id(),
            signer_device_generation: f.local.device.generation(),
            signer_public_key: f.local.device.signing_key().public_key(),
            iroh_endpoint_id: f.local.endpoint.endpoint_id(),
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        })
        .unwrap();
    let governance = vec![
        CanonicalBytes::from_value(&GovernancePage {
            index: 0,
            operations: BoundedVec::new(
                f.local
                    .authority
                    .operations()
                    .iter()
                    .map(|op| CanonicalBytes::from_value(op).unwrap())
                    .collect(),
            )
            .unwrap(),
            last: true,
            ext: Default::default(),
        })
        .unwrap(),
    ];
    let slot = MailboxSigningKey::from_seed([60 + source_index as u8; 32].into());
    let root = f.local.mnemonic.derive_mailbox_root(store).unwrap();
    let image = f
        .store
        .mailbox()
        .prepare_control_image(
            f.local.account(),
            owner_publication_image(f, 1, 1, 1),
            |_| Some(owner_service().public_key()),
        )
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let ownership = f
        .store
        .mailbox()
        .publication_authority(
            f.local.account(),
            store,
            &f.local.device,
            hub_crypto::mailbox::slot_id(slot.public_key(), store).unwrap(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let prepared = prepare_authority_publication(
        AuthorityPublication {
            ownership: &ownership,
            account: f.local.account(),
            manifest,
            card: &card,
            certificate: CanonicalBytes::from_value(&f.local.certificate).unwrap(),
            governance: &governance,
            store,
            allocation: root.allocation(),
            record_id: [7; 32],
            revision: 1,
            expected_current: None,
            slot: &slot,
            seal_key: &locator.seal_key,
        },
        &f.local.device,
        &mut Entropy(140),
    )
    .unwrap();
    (
        Source {
            id: store,
            pin: owner_service().public_key(),
            head: CanonicalBytes::from_value(prepared.head()).unwrap(),
            pages: prepared.pages().to_vec(),
            calls: Mutex::new(Vec::new()),
            fail: false,
            retry_later: 0,
            delay: std::time::Duration::ZERO,
            change_latest: false,
            unknown_head: false,
        },
        locator,
    )
}
