//! Fallible entropy acquisition.

use crate::EntropyError;

/// Injectable entropy boundary. Production uses [`OsEntropy`].
pub trait EntropySource {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OsEntropy;

impl EntropySource for OsEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        getrandom::fill(destination).map_err(|_| EntropyError::Unavailable)
    }
}

/// A1: a fresh random part for a message-creating DM's delivery id.
pub fn new_delivery_id_salt(
    entropy: &mut impl EntropySource,
) -> Result<hub_core::direct_message::DeliveryIdSalt, EntropyError> {
    let mut salt = [0; hub_core::direct_message::DELIVERY_ID_SALT_BYTES];
    entropy.fill(&mut salt)?;
    Ok(salt)
}
