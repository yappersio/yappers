//! Which device a direct message file's fetch dials next (`super::fetch_from_sources`).
//!
//! An offline device answers nothing, so its dial ends only at its timeout. It must not hold up
//! a device that can serve the file: devices known to be reachable are dialed first, those whose
//! dial just failed last ([`Reach`]), and the next dial starts [`DIAL_STAGGER`] after the last
//! one while that still runs ([`StaggeredDials`]). Only the dials overlap: the file is asked of
//! one connected device at a time.

use std::{
    future::{Future, poll_fn},
    pin::Pin,
    task::Poll,
    time::Duration,
};

use tokio::time::Instant;

/// How long a dial runs alone before the next one starts beside it: a reachable device answers
/// within it, over a relay too.
pub(super) const DIAL_STAGGER: Duration = Duration::from_secs(1);

/// What this device knows of another one's reachability before it dials it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    /// It has a connection with this device, answered it lately or shows online in a Space.
    Reachable,
    Unknown,
    /// Its last dial just failed.
    Unreachable,
}

/// The places of `reach`'s devices in the order they are dialed: by what is known of them, else
/// as they are given -- the device that sent the file first.
pub(super) fn ask_order(reach: &[Reach]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..reach.len()).collect();
    order.sort_by_key(|place| reach[*place]);
    order
}

/// Dials that overlap by [`DIAL_STAGGER`]. Dropping it ends the dials in flight.
pub(super) struct StaggeredDials<F> {
    /// The dials in flight, in the order they started.
    dials: Vec<Pin<Box<F>>>,
    /// When the next dial starts; `None` once there is none.
    next_at: Option<Instant>,
}

impl<F: Future> StaggeredDials<F> {
    pub(super) fn new() -> Self {
        Self {
            dials: Vec::new(),
            next_at: Some(Instant::now()),
        }
    }

    /// The next dial to end, `start` handing out further ones as they are due; `None` once every
    /// one ended. After an end the next dial starts at once.
    pub(super) async fn next(&mut self, mut start: impl FnMut() -> Option<F>) -> Option<F::Output> {
        loop {
            let next_at = self.next_at;
            tokio::select! {
                biased;
                ended = first_ended(&mut self.dials), if !self.dials.is_empty() => {
                    self.next_at = next_at.map(|_| Instant::now());
                    return Some(ended);
                }
                () = async {
                    match next_at {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                }, if next_at.is_some() => {
                    self.next_at = start().map(|dial| {
                        self.dials.push(Box::pin(dial));
                        Instant::now() + DIAL_STAGGER
                    });
                }
                else => return None,
            }
        }
    }
}

/// The first of `dials` to end, taken off them.
async fn first_ended<F: Future>(dials: &mut Vec<Pin<Box<F>>>) -> F::Output {
    poll_fn(|context| {
        for place in 0..dials.len() {
            if let Poll::Ready(ended) = dials[place].as_mut().poll(context) {
                drop(dials.remove(place));
                return Poll::Ready(ended);
            }
        }
        Poll::Pending
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn a_reachable_device_goes_first_and_the_sender_first_among_equals() {
        use Reach::{Reachable, Unknown, Unreachable};
        assert_eq!(ask_order(&[Unknown, Unknown, Unknown]), [0, 1, 2]);
        assert_eq!(ask_order(&[Unknown, Unreachable, Reachable]), [2, 0, 1]);
        assert_eq!(ask_order(&[Reachable, Reachable, Unknown]), [0, 1, 2]);
        assert_eq!(ask_order(&[Unreachable, Unknown, Unreachable]), [1, 0, 2]);
    }

    /// One device: how long its dial takes, and whether it connects.
    type Device = (&'static str, Duration, bool);

    /// Dials `devices` and returns when each dial started and which connected first, when.
    async fn dial(
        devices: &[Device],
    ) -> (
        Vec<(&'static str, Duration)>,
        Option<(&'static str, Duration)>,
    ) {
        let began = Instant::now();
        let started = RefCell::new(Vec::new());
        let mut queue = devices.iter().copied();
        let mut dials = StaggeredDials::new();
        let mut connected = None;
        while let Some((name, connects)) = dials
            .next(|| {
                let (name, takes, connects) = queue.next()?;
                started.borrow_mut().push((name, began.elapsed()));
                Some(async move {
                    tokio::time::sleep(takes).await;
                    (name, connects)
                })
            })
            .await
        {
            if connects {
                connected = Some((name, began.elapsed()));
                break;
            }
        }
        (started.into_inner(), connected)
    }

    const TIMEOUT: Duration = Duration::from_secs(15);
    const QUICK: Duration = Duration::from_millis(200);

    /// The owner's case: two offline devices no longer cost their timeouts before a device that
    /// holds the file is dialed.
    #[tokio::test(start_paused = true)]
    async fn an_offline_device_delays_a_reachable_one_by_the_stagger_only() {
        let (started, connected) = dial(&[
            ("offline", TIMEOUT, false),
            ("offline too", TIMEOUT, false),
            ("holder", QUICK, true),
        ])
        .await;
        assert_eq!(
            started,
            [
                ("offline", Duration::ZERO),
                ("offline too", DIAL_STAGGER),
                ("holder", 2 * DIAL_STAGGER)
            ]
        );
        assert_eq!(connected, Some(("holder", 2 * DIAL_STAGGER + QUICK)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_answers_within_the_stagger_is_dialed_alone() {
        let (started, connected) = dial(&[("holder", QUICK, true), ("other", QUICK, true)]).await;
        assert_eq!(started, [("holder", Duration::ZERO)]);
        assert_eq!(connected, Some(("holder", QUICK)));
    }

    /// A dial that ends without a connection starts the next one at once, and the end of them
    /// all is the end of the last timeout, not their sum.
    #[tokio::test(start_paused = true)]
    async fn a_failed_dial_starts_the_next_at_once_and_every_dial_ends() {
        let (started, _) = dial(&[("refuses", QUICK, false), ("next", QUICK, false)]).await;
        assert_eq!(started, [("refuses", Duration::ZERO), ("next", QUICK)]);

        let began = Instant::now();
        let (_, connected) =
            dial(&[("offline", TIMEOUT, false), ("offline too", TIMEOUT, false)]).await;
        assert_eq!(connected, None);
        assert_eq!(began.elapsed(), TIMEOUT + DIAL_STAGGER);
    }
}
