//! The two JSON Web Tokens the gateway signs: ES256 for APNs (its `.p8`
//! key), RS256 for Google's OAuth token exchange (the service account's key).
//! Both with `ring`, which the TLS stack already carries.

use data_encoding::{BASE64, BASE64URL_NOPAD};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, RSA_PKCS1_SHA256, RsaKeyPair},
};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("the key is not a PEM private key")]
    NotPem,
    #[error("the key is not a usable {0} key")]
    Rejected(&'static str),
    #[error("signing failed")]
    Signing,
}

/// The DER of the first `PRIVATE KEY` block of `pem`.
pub fn pem_private_key(pem: &str) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let body = pem
        .split("-----BEGIN PRIVATE KEY-----")
        .nth(1)
        .and_then(|rest| rest.split("-----END PRIVATE KEY-----").next())
        .ok_or(KeyError::NotPem)?;
    let base64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    BASE64
        .decode(base64.as_bytes())
        .map(Zeroizing::new)
        .map_err(|_| KeyError::NotPem)
}

fn signing_input(header: &serde_json::Value, claims: &serde_json::Value) -> String {
    format!(
        "{}.{}",
        BASE64URL_NOPAD.encode(header.to_string().as_bytes()),
        BASE64URL_NOPAD.encode(claims.to_string().as_bytes())
    )
}

/// An ES256 key (APNs' token-based authentication).
pub struct Es256Key {
    key: EcdsaKeyPair,
    rng: SystemRandom,
}

impl Es256Key {
    pub fn from_pem(pem: &str) -> Result<Self, KeyError> {
        let rng = SystemRandom::new();
        let der = pem_private_key(pem)?;
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng)
            .map_err(|_| KeyError::Rejected("ES256"))?;
        Ok(Self { key, rng })
    }

    /// `header.claims.signature`.
    pub fn sign(
        &self,
        header: &serde_json::Value,
        claims: &serde_json::Value,
    ) -> Result<String, KeyError> {
        let input = signing_input(header, claims);
        let signature = self
            .key
            .sign(&self.rng, input.as_bytes())
            .map_err(|_| KeyError::Signing)?;
        Ok(format!(
            "{input}.{}",
            BASE64URL_NOPAD.encode(signature.as_ref())
        ))
    }

    #[cfg(test)]
    pub fn public_key(&self) -> Vec<u8> {
        use ring::signature::KeyPair;
        self.key.public_key().as_ref().to_vec()
    }
}

/// An RS256 key (a Google service account's).
pub struct Rs256Key {
    key: RsaKeyPair,
    rng: SystemRandom,
}

impl Rs256Key {
    pub fn from_pem(pem: &str) -> Result<Self, KeyError> {
        let der = pem_private_key(pem)?;
        let key = RsaKeyPair::from_pkcs8(&der).map_err(|_| KeyError::Rejected("RS256"))?;
        Ok(Self {
            key,
            rng: SystemRandom::new(),
        })
    }

    pub fn sign(
        &self,
        header: &serde_json::Value,
        claims: &serde_json::Value,
    ) -> Result<String, KeyError> {
        let input = signing_input(header, claims);
        let mut signature = vec![0_u8; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &self.rng,
                input.as_bytes(),
                &mut signature,
            )
            .map_err(|_| KeyError::Signing)?;
        Ok(format!("{input}.{}", BASE64URL_NOPAD.encode(&signature)))
    }
}

#[cfg(test)]
pub mod test_keys {
    use data_encoding::BASE64;
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
    };

    /// A fresh P-256 key as an APNs `.p8` file holds it.
    pub fn p8_pem() -> String {
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            BASE64.encode(document.as_ref())
        )
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    use super::*;

    #[test]
    fn an_es256_token_verifies_with_its_public_key() {
        let key = Es256Key::from_pem(&test_keys::p8_pem()).unwrap();
        let token = key
            .sign(
                &serde_json::json!({"alg": "ES256", "kid": "KEY1234567"}),
                &serde_json::json!({"iss": "TEAM123456", "iat": 1_700_000_000}),
            )
            .unwrap();
        let (input, signature) = token.rsplit_once('.').unwrap();
        let signature = BASE64URL_NOPAD.decode(signature.as_bytes()).unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.public_key())
            .verify(input.as_bytes(), &signature)
            .unwrap();
        let header = BASE64URL_NOPAD
            .decode(input.split('.').next().unwrap().as_bytes())
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&header).unwrap()["kid"],
            "KEY1234567"
        );
    }

    #[test]
    fn a_key_that_is_not_pem_is_refused() {
        assert!(matches!(Es256Key::from_pem("nope"), Err(KeyError::NotPem)));
        assert!(Rs256Key::from_pem(&test_keys::p8_pem()).is_err());
    }
}
