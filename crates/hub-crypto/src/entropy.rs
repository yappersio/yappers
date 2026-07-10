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
