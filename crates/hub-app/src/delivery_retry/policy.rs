use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    pub(super) base_delay_ms: u64,
    pub(super) max_delay_ms: u64,
}

impl RetryPolicy {
    pub fn new(base_delay_ms: u64, max_delay_ms: u64) -> Result<Self, DeliveryRetryError> {
        if base_delay_ms == 0 || max_delay_ms < base_delay_ms {
            return Err(DeliveryRetryError::InvalidPolicy);
        }
        Ok(Self {
            base_delay_ms,
            max_delay_ms,
        })
    }

    #[must_use]
    pub fn next_retry_at(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
    ) -> u64 {
        let mut entropy = OsEntropy;
        self.next_retry_at_with_entropy(
            attempted_at_ms,
            prior_attempt_count,
            delivery_id,
            &mut entropy,
        )
    }

    pub fn next_retry_at_with_entropy(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
        entropy: &mut impl EntropySource,
    ) -> u64 {
        let delay = self.nominal_delay(prior_attempt_count);
        let span = u64::try_from((u128::from(delay) * u128::from(RETRY_JITTER_PERCENT)) / 100)
            .unwrap_or(u64::MAX);
        let lower = delay.saturating_sub(span);
        let upper = delay.saturating_add(span).min(self.max_delay_ms);
        let width = upper.saturating_sub(lower);
        let mut bytes = [0_u8; 8];
        let sample = if entropy.fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            fallback_jitter_sample(delivery_id, attempted_at_ms, prior_attempt_count)
        };
        let offset = if width == u64::MAX {
            sample
        } else {
            sample % (width + 1)
        };
        attempted_at_ms.saturating_add(lower.saturating_add(offset))
    }

    pub(super) fn nominal_delay(self, prior_attempt_count: u32) -> u64 {
        let multiplier = u64::from(RETRY_MULTIPLIER).saturating_pow(prior_attempt_count.min(31));
        self.base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_delay_ms)
    }
}

pub(super) fn fallback_jitter_sample(
    delivery_id: DeliveryId,
    attempted_at_ms: u64,
    prior_attempt_count: u32,
) -> u64 {
    let bytes = delivery_id.as_bytes();
    let first = u64::from_le_bytes(bytes[..8].try_into().expect("delivery id first half"));
    let second = u64::from_le_bytes(bytes[8..].try_into().expect("delivery id second half"));
    first
        ^ second.rotate_left(23)
        ^ attempted_at_ms.rotate_left(41)
        ^ u64::from(prior_attempt_count).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: RETRY_INITIAL_DELAY_MS,
            max_delay_ms: RETRY_MAXIMUM_DELAY_MS,
        }
    }
}
