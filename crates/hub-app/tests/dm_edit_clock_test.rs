//! D1-06: a user correcting a fast clock can still edit their visible DM.
//! Public authoring/ingress APIs only; no sockets or running background services.

use std::sync::Arc;

use hub_app::{FriendRequestIngress, HubApp, InitialVaultProtector};
use hub_core::{
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    hub_card::{HubCard, HubCardUnsigned},
    ids::IrohEndpointId,
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    sender_authority::ArtifactAuthorityPageSequence,
    wire::{ContentType, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_net::FriendControlBody;
use hub_store::{LocalIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE};

struct Account {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl Account {
    fn new(password: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new(password);
        let identity = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap()
            .account()
            .identity();
        let device = app
            .unlock_local_device_password(&password, 1)
            .unwrap()
            .into_shared_signing_device();
        Self {
            _directory: directory,
            app,
            identity,
            device,
        }
    }

    fn card(&self) -> HubCard {
        let account = self.identity.account_id();
        let manifest = self
            .app
            .current_manifest_authority(account)
            .unwrap()
            .manifest()
            .clone();
        let mut operations = self
            .app
            .store()
            .governance()
            .load_page(account, None, 512)
            .unwrap()
            .operations;
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: manifest.clone(),
            governance_operations: GovernanceProofOperations::new(operations).unwrap(),
            checkpoint: None,
            ext: Default::default(),
        };
        self.device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: account,
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.identity.iroh_endpoint_id(),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    *iroh::SecretKey::from_bytes(&[91; 32]).public().as_bytes(),
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(vec![]).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(vec![]).unwrap(),
                mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([92; 16]),
                ext: Default::default(),
            })
            .unwrap()
    }
}

fn accept_peer(local: &Account, peer: &Account, now: u64) {
    let requested = peer
        .app
        .friend_authoring()
        .request(
            Arc::clone(&peer.device),
            peer.app
                .current_manifest_authority(peer.identity.account_id())
                .unwrap(),
            &peer.card(),
            &local.card(),
            FriendDisplayName::new("Friend".to_owned()).unwrap(),
            None,
            now,
            &mut OsEntropy,
        )
        .unwrap();
    let mut pages = ArtifactAuthorityPageSequence::new(&requested.request.authority).unwrap();
    requested
        .authority_plan
        .for_each_page(|page| pages.accept_page(page).unwrap())
        .unwrap();
    pages.accept_eof().unwrap();
    let authority = pages.finalize().unwrap();
    let request_id = requested.request_id;
    FriendRequestIngress::new_with_authority(
        Arc::clone(&local.app),
        Arc::clone(&local.device),
        local
            .app
            .current_manifest_authority(local.identity.account_id())
            .unwrap(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(requested.request),
        &authority,
    )
    .unwrap();
    local
        .app
        .friend_authoring()
        .accept(
            Arc::clone(&local.device),
            local
                .app
                .current_manifest_authority(local.identity.account_id())
                .unwrap(),
            &local.card(),
            peer.identity.account_id(),
            request_id,
            now + 1,
            &mut OsEntropy,
        )
        .unwrap();
}

#[test]
fn a_visible_edit_can_be_replaced_after_correcting_a_fast_clock() {
    let local = Account::new("edit-clock-local");
    let peer = Account::new("edit-clock-peer");
    let now = hub_core::time::unix_now_ms().unwrap();
    accept_peer(&local, &peer, now);
    let account = local.identity.account_id();
    let friend = peer.identity.account_id();
    let original = local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            friend,
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"original",
            now + 2,
            &mut OsEntropy,
        )
        .unwrap();
    let target = original.envelope.delivery_id;
    let first = local
        .app
        .message_history()
        .edit_draft(account, friend, target, "first edit")
        .unwrap();
    local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            friend,
            first.content_type,
            &first.payload,
            now + 120_000,
            &mut OsEntropy,
        )
        .unwrap();
    assert_eq!(
        local
            .app
            .store()
            .message_archive()
            .edit(account, target)
            .unwrap()
            .unwrap()
            .edited_at_ms(),
        now + 120_000
    );
    // NTP or the user corrected the clock. This is a deliberate edit of the already-visible winner.
    let second = local
        .app
        .message_history()
        .edit_draft(account, friend, target, "corrected edit")
        .unwrap();
    let result = local.app.friend_packet_authoring().enqueue(
        Arc::clone(&local.device),
        local.app.current_manifest_authority(account).unwrap(),
        friend,
        second.content_type,
        &second.payload,
        now + 1_000,
        &mut OsEntropy,
    );
    assert!(
        result.is_ok(),
        "a new local edit should follow its observed edit even after clock correction: {result:?}"
    );
}
