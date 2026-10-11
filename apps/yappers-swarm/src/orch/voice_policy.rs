//! One voice session per account, the app's Discord-like policy: a device
//! that joins voice takes its account's session over, and the account's
//! device that was in voice leaves. A plan that puts two devices of one
//! account in voice at once -- a sibling joining the channel its sibling
//! speaks in, or one account in two voice Spaces -- therefore plans a
//! takeover the voice checks do not model (`voice_speaker_not_sending`,
//! `voice_membership_mismatch`).
//!
//! [`one_session_per_account`] keeps the voice plan to one device per
//! account at a time, with a margin around each stay: a speaker whose
//! account already speaks elsewhere is replaced by another member's first
//! device, and a listener session that would overlap a stay of its account
//! moves to a device of another member that is free then (dropped only when
//! none is). It draws nothing from the seed's streams, so the rest of the
//! plan stays as it was.

use std::collections::{BTreeMap, BTreeSet};

use super::plan::{PlanAccount, PlanSpace, PlanVoice};

/// Time kept clear around each stay: the leave of one device and the join
/// of the next must not meet.
pub const MARGIN_MS: u64 = 10_000;

/// The accounts in `space` from the start to the end: the owner and the
/// members who join before the activity window and are not removed.
fn steady_accounts(space: &PlanSpace) -> Vec<String> {
    let removed: BTreeSet<&String> = space
        .kick
        .iter()
        .chain(space.leave.iter())
        .map(|removal| &removal.account)
        .collect();
    std::iter::once(&space.owner)
        .chain(
            space
                .members
                .iter()
                .filter(|member| member.at_ms.is_none())
                .map(|member| &member.account),
        )
        .filter(|account| !removed.contains(account))
        .cloned()
        .collect()
}

/// Whether `[from, to]` (widened by the margin) meets any of `spans`.
fn overlaps(spans: &[(u64, u64)], from: u64, to: u64) -> bool {
    spans.iter().any(|(start, end)| {
        from.saturating_sub(MARGIN_MS) <= *end && to.saturating_add(MARGIN_MS) >= *start
    })
}

/// Keeps `voice` to one device in voice per account at a time (see the
/// module doc); answers how many listener sessions it dropped.
pub fn one_session_per_account(
    voice: &mut [PlanVoice],
    spaces: &[PlanSpace],
    accounts: &[PlanAccount],
) -> usize {
    let first_device = |account: &str| -> Option<String> {
        accounts
            .iter()
            .find(|candidate| candidate.id == account)
            .and_then(|candidate| candidate.devices.first().cloned())
    };
    let mut busy: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    // Speakers first: each holds its account for the whole voice window.
    for planned in voice.iter_mut() {
        let (start, end) = (planned.start_ms, planned.end_ms);
        let space = spaces.iter().find(|space| space.id == planned.space);
        for index in 0..planned.speakers.len() {
            let account = planned.speakers[index].account.clone();
            if !busy
                .get(&account)
                .is_some_and(|spans| overlaps(spans, start, end))
            {
                busy.entry(account).or_default().push((start, end));
                continue;
            }
            // Another member that stays from the start, not in voice yet.
            let taken: BTreeSet<String> = planned
                .speakers
                .iter()
                .map(|speaker| speaker.account.clone())
                .collect();
            let replacement = space.and_then(|space| {
                steady_accounts(space).into_iter().find(|candidate| {
                    !taken.contains(candidate)
                        && !busy
                            .get(candidate)
                            .is_some_and(|spans| overlaps(spans, start, end))
                })
            });
            if let Some(account) = replacement
                && let Some(device) = first_device(&account)
            {
                planned.speakers[index].account.clone_from(&account);
                planned.speakers[index].device = device;
                busy.entry(account).or_default().push((start, end));
            }
        }
    }
    // Listener sessions in join order across every voice Space.
    let mut order: Vec<(u64, usize, usize)> = voice
        .iter()
        .enumerate()
        .flat_map(|(space, planned)| {
            planned
                .sessions
                .iter()
                .enumerate()
                .map(move |(session, planned)| (planned.join_ms, space, session))
        })
        .collect();
    order.sort_unstable();
    let mut dropped: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (_, space, session) in order {
        let (account, join_ms, leave_ms) = {
            let planned = &voice[space].sessions[session];
            (planned.account.clone(), planned.join_ms, planned.leave_ms)
        };
        let free = |account: &str, busy: &BTreeMap<String, Vec<(u64, u64)>>| {
            !busy
                .get(account)
                .is_some_and(|spans| overlaps(spans, join_ms, leave_ms))
        };
        let chosen = if free(&account, &busy) {
            Some(account)
        } else {
            // Another member of the Space whose account is free then.
            spaces
                .iter()
                .find(|candidate| candidate.id == voice[space].space)
                .map(steady_accounts)
                .unwrap_or_default()
                .into_iter()
                .find(|candidate| free(candidate, &busy))
        };
        let device = chosen.as_deref().and_then(|account| {
            accounts
                .iter()
                .find(|candidate| candidate.id == account)
                .and_then(|candidate| candidate.devices.first().cloned())
        });
        match (chosen, device) {
            (Some(account), Some(device)) => {
                let planned = &mut voice[space].sessions[session];
                if planned.account != account {
                    planned.account.clone_from(&account);
                    planned.device = device;
                }
                busy.entry(account).or_default().push((join_ms, leave_ms));
            }
            _ => {
                dropped.insert((space, session));
            }
        }
    }
    for (space, planned) in voice.iter_mut().enumerate() {
        let mut index = 0;
        planned.sessions.retain(|_| {
            let keep = !dropped.contains(&(space, index));
            index += 1;
            keep
        });
    }
    dropped.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Every device in voice, per account, as `(join, leave)` spans.
    fn stays(plan: &crate::orch::plan::Plan) -> BTreeMap<String, Vec<(u64, u64, String)>> {
        let mut stays: BTreeMap<String, Vec<(u64, u64, String)>> = BTreeMap::new();
        for voice in &plan.voice {
            for speaker in &voice.speakers {
                stays.entry(speaker.account.clone()).or_default().push((
                    voice.start_ms,
                    voice.end_ms,
                    speaker.device.clone(),
                ));
            }
            for session in &voice.sessions {
                stays.entry(session.account.clone()).or_default().push((
                    session.join_ms,
                    session.leave_ms,
                    session.device.clone(),
                ));
            }
        }
        stays
    }

    #[test]
    fn a_sibling_listener_moves_to_another_member() {
        // Seed 1's smoke planned both listeners on the speaker's siblings.
        let plan = crate::orch::plan::generate(&Config::smoke());
        let voice = &plan.voice[0];
        let speakers: BTreeSet<&String> = voice.speakers.iter().map(|s| &s.account).collect();
        assert!(!voice.sessions.is_empty());
        assert!(
            voice
                .sessions
                .iter()
                .all(|s| !speakers.contains(&s.account))
        );
    }

    #[test]
    fn no_account_has_two_devices_in_voice_at_once() {
        for seed in 1..=40 {
            for base in [Config::smoke(), Config::default()] {
                let mut config = base;
                config.seed = seed;
                let plan = crate::orch::plan::generate(&config);
                for (account, mut spans) in stays(&plan) {
                    spans.sort_unstable();
                    for pair in spans.windows(2) {
                        assert!(
                            pair[0].1 + MARGIN_MS < pair[1].0,
                            "seed {seed}: {account} is in voice on {} and {} at once",
                            pair[0].2,
                            pair[1].2
                        );
                    }
                }
                for voice in &plan.voice {
                    assert!(!voice.speakers.is_empty());
                }
            }
        }
    }
}
