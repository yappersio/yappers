//! Iroh endpoint secret material without an Iroh dependency in the crypto boundary.

use std::fmt;

use ed25519_dalek::SigningKey;
use hub_core::ids::IrohEndpointId;
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{EntropySource, error::EntropyError};

pub struct IrohEndpointSecret(Zeroizing<[u8; 32]>);

// The only field is a Zeroizing buffer, which wipes it on drop.
impl ZeroizeOnDrop for IrohEndpointSecret {}

// The real field type: zeroize's own Zeroizing buffer, which implements the marker.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<Zeroizing<[u8; 32]>>();
};

impl IrohEndpointSecret {
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, EntropyError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut bytes[..])?;
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    #[must_use]
    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.0)
    }

    #[must_use]
    pub fn endpoint_id(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(SigningKey::from_bytes(&self.0).verifying_key().to_bytes())
    }
}

impl fmt::Debug for IrohEndpointSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IrohEndpointSecret")
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use crate::{EntropyError, EntropySource};

    use super::IrohEndpointSecret;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }

    #[test]
    fn generated_secret_round_trips_and_debug_is_redacted() {
        let secret = IrohEndpointSecret::generate(&mut PatternEntropy(37)).unwrap();
        assert_eq!(&*secret.to_bytes(), &[37; 32]);
        assert_ne!(secret.endpoint_id().as_bytes(), &[0; 32]);
        assert_eq!(
            format!("{secret:?}"),
            "IrohEndpointSecret { secret: \"[REDACTED]\" }"
        );
    }
}
