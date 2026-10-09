//! Android voice privacy policy: real DSP speech resets the ten-minute mute deadline.
pub(crate) struct VoiceIdlePolicy {
    last: std::time::Duration,
    reset: u64,
    fired: bool,
}
impl VoiceIdlePolicy {
    pub(crate) fn new(reset: u64) -> Self {
        Self {
            last: std::time::Duration::ZERO,
            reset,
            fired: false,
        }
    }
    pub(crate) fn observe(
        &mut self,
        elapsed: std::time::Duration,
        voiced: bool,
        muted: bool,
        reset: u64,
    ) -> bool {
        if voiced || muted || reset != self.reset {
            self.last = elapsed;
            self.reset = reset;
            self.fired = false;
            return false;
        }
        if !self.fired && elapsed.saturating_sub(self.last) >= std::time::Duration::from_secs(600) {
            self.fired = true;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn idle_voice_policy_uses_virtual_time_and_explicit_unmute_reset() {
        use super::VoiceIdlePolicy;
        use std::time::Duration;
        let mut policy = VoiceIdlePolicy::new(0);
        assert!(!policy.observe(Duration::from_secs(599), false, false, 0));
        assert!(policy.observe(Duration::from_secs(600), false, false, 0));
        assert!(!policy.observe(Duration::from_secs(601), false, false, 0));
        assert!(!policy.observe(Duration::from_secs(700), false, false, 1));
        assert!(!policy.observe(Duration::from_secs(1299), false, false, 1));
        assert!(policy.observe(Duration::from_secs(1300), false, false, 1));
    }
    #[test]
    fn voiced_frames_and_manual_mute_do_not_accumulate_idle_debt() {
        use super::VoiceIdlePolicy;
        use std::time::Duration;
        let mut policy = VoiceIdlePolicy::new(0);
        assert!(!policy.observe(Duration::from_secs(599), true, false, 0));
        assert!(!policy.observe(Duration::from_secs(600), false, false, 0));
        assert!(!policy.observe(Duration::from_secs(1400), false, true, 0));
        assert!(!policy.observe(Duration::from_secs(1401), false, false, 1));
    }
}
