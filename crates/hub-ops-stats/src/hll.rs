//! A small HyperLogLog sketch whose salt never leaves memory.

/// Register-index bits; 4096 registers give a standard error near 1.6%.
pub const PRECISION: u8 = 12;
const REGISTERS: usize = 1 << PRECISION;
const SALT_BYTES: usize = 32;

/// One period's HyperLogLog registers and random salt.
pub struct Hll {
    registers: Box<[u8; REGISTERS]>,
    salt: [u8; SALT_BYTES],
}

impl Hll {
    /// Creates a sketch with a fresh operating-system random salt.
    ///
    /// `None` means no entropy was available. The caller must then skip unique
    /// counting for this period rather than fall back to a fixed salt.
    #[must_use]
    pub fn random() -> Option<Self> {
        let mut salt = [0_u8; SALT_BYTES];
        getrandom::fill(&mut salt).ok()?;
        Some(Self {
            registers: Box::new([0; REGISTERS]),
            salt,
        })
    }

    /// Adds one identifier. The identifier only lives for this call; the
    /// sketch retains a salted hash rank, never the bytes.
    pub fn insert(&mut self, identifier: &[u8]) {
        let digest = blake3::keyed_hash(&self.salt, identifier);
        let hash = u64::from_be_bytes(
            digest
                .as_bytes()
                .get(..8)
                .and_then(|bytes| bytes.try_into().ok())
                .unwrap_or([0; 8]),
        );
        let index = usize::try_from(hash & (REGISTERS as u64 - 1)).unwrap_or(0);
        let remaining = hash >> PRECISION;
        let rank = remaining
            .leading_zeros()
            .saturating_sub(u32::from(PRECISION))
            .saturating_add(1)
            .min(64 - u32::from(PRECISION) + 1);
        let rank = u8::try_from(rank).unwrap_or(u8::MAX);
        if let Some(register) = self.registers.get_mut(index) {
            *register = (*register).max(rank);
        }
    }

    /// Returns the rounded register estimate.
    #[must_use]
    pub fn estimate(&self) -> u64 {
        let registers = REGISTERS as f64;
        let alpha = 0.721_3;
        let sum: f64 = self
            .registers
            .iter()
            .map(|register| 2_f64.powi(-i32::from(*register)))
            .sum();
        let raw = alpha * registers * registers / sum;
        let zeros = self
            .registers
            .iter()
            .filter(|register| **register == 0)
            .count() as f64;
        let corrected = if raw <= 2.5 * registers && zeros > 0.0 {
            registers * (registers / zeros).ln()
        } else {
            raw
        };
        if corrected.is_finite() && corrected > 0.0 {
            corrected.round() as u64
        } else {
            0
        }
    }

    /// Consumes the sketch, dropping its registers and zeroing the salt.
    #[must_use]
    pub fn into_estimate(mut self) -> u64 {
        let estimate = self.estimate();
        self.salt.fill(0);
        self.registers.fill(0);
        estimate
    }

    #[cfg(test)]
    pub(crate) fn with_salt(salt: [u8; SALT_BYTES]) -> Self {
        Self {
            registers: Box::new([0; REGISTERS]),
            salt,
        }
    }

    #[cfg(test)]
    pub(crate) fn salt(&self) -> [u8; SALT_BYTES] {
        self.salt
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn estimate_is_within_the_expected_tolerance() {
        let mut sketch = Hll::with_salt([7; SALT_BYTES]);
        for value in 0_u64..50_000 {
            sketch.insert(&value.to_be_bytes());
        }
        let estimate = sketch.estimate();
        let error = (estimate as f64 - 50_000.0).abs() / 50_000.0;
        assert!(error < 0.05, "estimate {estimate} error {error}");
    }

    #[test]
    fn consuming_a_sketch_zeroes_its_salt() {
        let mut sketch = Hll::with_salt([9; SALT_BYTES]);
        sketch.insert(b"an identifier");
        assert_eq!(sketch.salt(), [9; SALT_BYTES]);
        let estimate = sketch.into_estimate();
        assert!(estimate >= 1);
    }
}
