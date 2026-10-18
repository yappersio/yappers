use super::*;

/// R-NET-4: an optional subsystem of a running account network that did not
/// start, or stopped working. The network runs without it; a retried one
/// starts again once it can.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountNetworkDegradation {
    pub child: AccountNetworkChildRuntime,
    pub error: String,
    /// Whether the runtime tries it again, with bounded backoff.
    pub retrying: bool,
}

/// The optional subsystems a runtime runs without, and when each retried one
/// is due again.
#[derive(Debug, Default)]
pub(super) struct Degradations(pub(super) BTreeMap<AccountNetworkChildRuntime, Degraded>);

#[derive(Debug)]
pub(super) struct Degraded {
    pub(super) error: String,
    pub(super) failures: u32,
    pub(super) retry_at: Option<Instant>,
}

impl Degradations {
    /// Records that `child` failed with `error`, warning of it; a retried
    /// one is due again after a backoff that doubles with each failure, up
    /// to [`MAX_OPTIONAL_RETRIES`] times.
    pub(super) fn note(
        &mut self,
        child: AccountNetworkChildRuntime,
        error: impl Display,
        retry: bool,
    ) {
        let failures = self
            .0
            .get(&child)
            .map_or(1, |degraded| degraded.failures.saturating_add(1));
        let retry = retry && failures <= MAX_OPTIONAL_RETRIES;
        let retry_at = retry.then(|| Instant::now() + optional_retry_delay(failures));
        tracing::warn!(
            child = child.as_code(),
            %error,
            failures,
            retry,
            "account network: running without an optional subsystem"
        );
        self.0.insert(
            child,
            Degraded {
                error: error.to_string(),
                failures,
                retry_at,
            },
        );
    }

    pub(super) fn clear(&mut self, child: AccountNetworkChildRuntime) {
        if self.0.remove(&child).is_some() {
            tracing::info!(
                child = child.as_code(),
                "account network: an optional subsystem runs again"
            );
        }
    }

    /// Whether a retried `child` is due at `now`.
    pub(super) fn due(&self, child: AccountNetworkChildRuntime, now: Instant) -> bool {
        self.0
            .get(&child)
            .and_then(|degraded| degraded.retry_at)
            .is_some_and(|retry_at| retry_at <= now)
    }

    pub(super) fn next_retry(&self) -> Option<Instant> {
        self.0
            .values()
            .filter_map(|degraded| degraded.retry_at)
            .min()
    }

    pub(super) fn report(&self) -> impl Iterator<Item = AccountNetworkDegradation> + '_ {
        self.0
            .iter()
            .map(|(child, degraded)| AccountNetworkDegradation {
                child: *child,
                error: degraded.error.clone(),
                retrying: degraded.retry_at.is_some(),
            })
    }
}

/// The wait before the `failures`th retry: doubling from
/// [`OPTIONAL_RETRY_BASE`] up to [`OPTIONAL_RETRY_CAP`], then somewhere from
/// half of it to all of it, so devices that failed together do not retry in
/// step.
pub(crate) fn optional_retry_delay(failures: u32) -> Duration {
    crate::backoff::jittered(OPTIONAL_RETRY_BASE, OPTIONAL_RETRY_CAP, failures)
}
