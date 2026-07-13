//! Iroh endpoint secret material without an Iroh dependency in the crypto boundary.

use std::fmt;

use zeroize::Zeroizing;

use crate::{EntropySource, error::EntropyError};

pub struct IrohEndpointSecret(Zeroizing<[u8; 32]>);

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
        assert_eq!(
            format!("{secret:?}"),
            "IrohEndpointSecret { secret: \"[REDACTED]\" }"
        );
    }
}
