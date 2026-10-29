//! Content/history fixtures establish consent through current signed R and decision gates.
//! Shared control setup uses real root/device credentials and never fabricates a receipt.
use super::{LocalAccount, PatternEntropy, SECOND_MNEMONIC};
use hub_app::HubApp;
use hub_core::{
    friend::FriendDisplayName,
    hub_card::HubCardUnsigned,
    ids::FriendRequestId,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::WireVersion,
};
use std::sync::Arc;
#[path = "request_admission.rs"]
mod admission;
#[path = "../../src/friend_test_support/setup.rs"]
#[allow(dead_code, reason = "shared fixture also serves discovery-epoch tests")]
mod setup;

/// Installs current signed own control for exactly the stored fixture credentials.
pub(super) fn install_current(app: &HubApp, account: &LocalAccount) {
    setup::install_local(
        app,
        &account.mnemonic,
        &account.device,
        std::slice::from_ref(&account.authorization),
    );
    app.install_local_hub_card(&card(account), 1000).unwrap();
}

/// Creates the standard content peer through real request admission and local consent.
pub(super) async fn establish_accepted_peer_account(
    app: &Arc<HubApp>,
    local: &LocalAccount,
) -> LocalAccount {
    establish_accepted_peer_account_with(app, local, SECOND_MNEMONIC, 70, 41).await
}

/// Creates an independently keyed peer without substituting the local account's credentials.
pub(super) async fn establish_accepted_peer_account_with(
    app: &Arc<HubApp>,
    local: &LocalAccount,
    mnemonic: &str,
    device_marker: u8,
    request_marker: u8,
) -> LocalAccount {
    let peer = LocalAccount::new_with(mnemonic, device_marker);
    let directory = tempfile::tempdir().unwrap();
    let peer_app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    peer.install(&peer_app);
    setup::install_peer(
        app,
        &peer.mnemonic,
        &peer.device,
        std::slice::from_ref(&peer.authorization),
    );
    setup::install_peer_card(app, &card(&peer), std::slice::from_ref(&peer.authorization));
    setup::install_peer(
        &peer_app,
        &local.mnemonic,
        &local.device,
        std::slice::from_ref(&local.authorization),
    );
    setup::install_peer_card(
        &peer_app,
        &card(local),
        std::slice::from_ref(&local.authorization),
    );
    let requested = peer_app
        .friend_authoring()
        .request(
            peer.device.as_ref(),
            peer_app
                .current_manifest_authority(peer.root.account_id())
                .unwrap(),
            &card(&peer),
            &card(local),
            FriendDisplayName::new("Content peer".to_owned()).unwrap(),
            1000,
            &mut PatternEntropy(request_marker),
        )
        .unwrap();
    assert_eq!(
        requested.request_id,
        FriendRequestId::from_bytes([request_marker; 16])
    );
    admission::admit(
        Arc::clone(app),
        &local.device,
        &requested.request,
        std::slice::from_ref(&peer.authorization),
        1500,
    )
    .await
    .unwrap();
    app.friend_authoring()
        .accept(
            local.device.as_ref(),
            app.current_manifest_authority(local.root.account_id())
                .unwrap(),
            &card(local),
            peer.root.account_id(),
            requested.request_id,
            2500,
            &mut PatternEntropy(request_marker.wrapping_add(56)),
        )
        .unwrap();
    peer
}

/// Builds exact current authority pages for an already signed ordinary packet.
pub(super) fn packet_authority(
    account: &LocalAccount,
    packet: &hub_core::packet::PacketEnvelope,
) -> (ArtifactAuthorityCarrier, ArtifactAuthorityPagePlan) {
    let source = ArtifactAuthorityEvidenceSource::new(
        account.manifest.clone(),
        Arc::from(vec![account.authorization.clone()]),
        None,
    )
    .unwrap();
    let current = account
        .device
        .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            signer_device_id: account.device.device_id(),
            signer_device_generation: account.device.generation(),
            current_authority: source.commitment().clone(),
        })
        .unwrap();
    prepare_packet_authority(packet, source.clone(), Some((current, source)))
        .unwrap()
        .into_parts()
}

/// Completes the actual page sequence before passing evidence to packet ingress.
pub(super) fn finalize_authority(
    carrier: &ArtifactAuthorityCarrier,
    plan: &ArtifactAuthorityPagePlan,
) -> FinalizedArtifactAuthorityEvidence {
    plan.validate_for_carrier(carrier).unwrap();
    let mut sequence = ArtifactAuthorityPageSequence::new(carrier).unwrap();
    let mut cursor = plan.cursor();
    while let Some(page) = cursor.next_page().unwrap() {
        sequence.accept_page(&page).unwrap();
    }
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

fn card(account: &LocalAccount) -> hub_core::hub_card::HubCard {
    account
        .device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account.root.account_id(),
            rotation_epoch: 1,
            signer_device_id: account.device.device_id(),
            signer_device_generation: account.device.generation(),
            signer_public_key: account.device.signing_key().public_key(),
            iroh_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes(
                *account.endpoint_secret.public().as_bytes(),
            ),
            route: None,
            manifest_id: account.manifest.manifest_id,
            manifest_generation: account.manifest.id_body.generation,
            inline_manifest_proof: None,
        })
        .unwrap()
}
