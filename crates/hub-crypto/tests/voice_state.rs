use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    voice_state::SignedVoiceState,
    wire::Ed25519PublicKey,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, verify_voice_state_signature,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/voice-state-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

struct FixedEntropy(u8);

impl EntropySource for FixedEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}

#[test]
fn voice_state_matches_independent_openssl_vectors() {
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());
    // Device 0x05 x32 generation 1, whose signing seed is 0x05 x32 too.
    let participant = DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap();
    assert_eq!(participant.signing_key().public_key(), public_key);

    for name in ["state", "leaving"] {
        let signed_bytes = vector(&format!("{name}.signed"));
        let state: SignedVoiceState = decode_canonical_body(&signed_bytes).unwrap();
        verify_voice_state_signature(public_key, &state).unwrap();

        // Ed25519 is deterministic: the device signs exactly the vector.
        let resigned = participant
            .sign_voice_state(state.unsigned.clone())
            .unwrap();
        assert_eq!(
            encode_canonical_body(&resigned).unwrap(),
            signed_bytes,
            "{name}"
        );

        let mut replayed = state;
        replayed.unsigned.sequence += 1;
        assert!(matches!(
            verify_voice_state_signature(public_key, &replayed),
            Err(CryptoError::InvalidSignature)
        ));
    }
}
