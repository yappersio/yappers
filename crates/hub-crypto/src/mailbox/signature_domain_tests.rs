//! Independent fixed-domain Ed25519 transcript vectors; no authority is inferred.
#![allow(clippy::unwrap_used)]
use super::{MailboxSigningKey, PersistentDomain, verify_persistent};

#[test]
fn every_persistent_domain_has_its_independent_transcript_vector() {
    // Independently generated with Python cryptography Ed25519 and explicit TX framing.
    let key = MailboxSigningKey::from_seed([7; 32].into());
    let body = &[1, 2, 3, 2, 1, 4];
    let cases = [
        (
            PersistentDomain::Descriptor,
            0,
            "602e5ac9f4f49e829d22a5cf91062c42161180f233ef3a83e681d992e4f470f64e4b357b566d885206134e1de369de510fb3ee93424ae7cb4c565b003c4be209",
        ),
        (
            PersistentDomain::Catalog,
            0,
            "49f9a32d5bf969a935f0fd1237ecfc7617483d64dd05ecf132f6ac004d749c122e8fd66243a88ea321f01f530f10a82aecc3841c716238cbe60c232770c6ad03",
        ),
        (
            PersistentDomain::Ticket,
            2,
            "7ae8ef7c8735b38fd500144cc23f779c95b2575493f0ad20c6fe1e9321d960f3558ce266c994d32575f30c2ae14a96fe50f76044637b2f26215079bbe8700607",
        ),
        (
            PersistentDomain::DeviceCertificate,
            1,
            "0d35ec4dd236659100d817f79f6fdf0a2984bcf82a172e28dbc65367187062bc24423d219a9757874f55834426e4dfa5ade7d2e53ccda9dc6c045a3dc9b5cc0a",
        ),
        (
            PersistentDomain::StoreIntroduction,
            0,
            "721151837840875a9e11cca1e3b31ae4aa09e88e67d683ba279afcd50f88ccdfe0d06e248de84a58b5b51a7c6c98b0b74a36aabe609a43932067cee3b435b40a",
        ),
        (
            PersistentDomain::RequestBootstrap,
            1,
            "312e8ee9c587ec915adace6827b07362631cda9b21340276df91ce29fcc7d09706e2d2338dd83171043e6023ef28846a93b0c1d040e84d66b09e5839e5f3a305",
        ),
        (
            PersistentDomain::Request,
            1,
            "3f8b782db18ce465b05d00cc384aa65a5284ec378c10e51409839dcffe95420a4aab4b00fe8aac1934c030d4eb5691255b72c5d471625b45562f2145a03e6208",
        ),
        (
            PersistentDomain::TicketExchange,
            2,
            "5af044408de85854baa3aec6e69d027b2db869c8fe68233030e8e19d3f6739ea0051715e970c0161cef2ed5260d56f95dc4b45348b0c8760deb14472b8851405",
        ),
        (
            PersistentDomain::ArtifactAuthority,
            1,
            "d6a68e3a7a0bee9f484a50833fb45c08fb0ccad7b772db80119f807d85b964fe9afdbb358b704d8e44e4e39f0b3ad15ffd31707c834421c86bf6e0b75fedd30a",
        ),
        (
            PersistentDomain::Allocation,
            0,
            "4d1a374965ab39f1c5352292d41a40ffb30e699f218bfcc5f45bbafec9a8151a969eade7a432e148723ceedfd0b981e9bcfb9b0b0ea1c19a2db8d35d67701801",
        ),
        (
            PersistentDomain::SlotRoster,
            0,
            "b582b370ee1d24eb49ce8bd73a77d677f95fb3bb39f9ddf7188739e03d40d9ada35c9c3246bda098e66207657f6ee92a3b36d5f06efaeceda4050d5ce07e510d",
        ),
        (
            PersistentDomain::SlotProposal,
            5,
            "0f0a7d87e128dc0e91f83ad2370dde1b770b30cad3a8301426a43a5eef2dad6d29e91f820d6552d9583af019e7000c0b9dbb0bd11cdfa6a1cd4bb025d9b63c00",
        ),
        (
            PersistentDomain::SlotProposals,
            0,
            "9f92161dafb843ea919a0c38a2ea178250cbc111e9a5c4264918995cb5b1f9d1ba6ae7608ce085e23b040cbc6e9020db18b7616ca114e4f95a016559010b4f01",
        ),
        (
            PersistentDomain::Record,
            2,
            "bfc4b004a75b20bee93e697b108e0347c69a07a747ce46545df80ce018b97619c151ed4db05e4d998bca2f371e3cc2ad77b638a0f197c8f155ef8b93e6436f03",
        ),
        (
            PersistentDomain::RecoveryRecord,
            8,
            "37e2e327fdbe8ae4003e4bcdd51a3beb3bf12ce07ce87ee7b9ea9e4feec7868485f6510b25510df76fb9f72149eb55eb194f780891dcbe12b1bec37c0413770b",
        ),
        (
            PersistentDomain::AccountAuthority,
            0,
            "c40c2e90605bf7467fed039faf5e1ae4203779efcd8adc802a41f13d14c2cd520f37783ab91f9c94344a0a82da829b9426a8a9505378131ec00661cc0cd27407",
        ),
        (
            PersistentDomain::DeviceReceipt,
            0,
            "f909b3e58171e02e5e5f43498d25ec8a07d3df53230453604559f950a6402509f793f4493643202ee7636bf5dbec51f4bedef37108874391f3546a9db8280602",
        ),
        (
            PersistentDomain::RequestWork,
            1,
            "cc2f9f909f385344cfe73306cd9e5131eea91c1ec42c6311f04670caa0b3f16bc7d45c1d8407ba17ded507d9672ed6e44bb66ab3e983966edca36f0cac676e0e",
        ),
    ];
    for (domain, count, golden) in cases {
        let fields: Vec<Vec<u8>> = (0..count).map(|i| vec![i + 1]).collect();
        let borrowed: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
        let signature = key.sign_persistent(domain, &borrowed, body).unwrap();
        assert_eq!(data_encoding::HEXLOWER.encode(signature.as_bytes()), golden);
        verify_persistent(key.public_key(), domain, &borrowed, body, signature).unwrap();
        assert!(
            verify_persistent(
                key.public_key(),
                domain,
                &borrowed,
                &[1, 2, 3, 2, 1, 5],
                signature
            )
            .is_err()
        );
    }
}
