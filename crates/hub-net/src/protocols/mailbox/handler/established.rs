//! MB-2/MB-7: one notion of "established" across the store and the network. An endpoint
//! that authenticates an allocation the store counts as established is named to the router
//! as a known peer, so its later connections use the lane strangers never reach and its
//! small frames and replies come from reserves no stranger source touches. The registry is
//! bounded per allocation (endpoints and live connections) and in allocations (least
//! recently used first), and it forgets any allocation the store no longer counts as
//! established, so fresh accounts can never squat the lane until a restart.
//!
//! A second registry of the same kind names the accounts that signed in but are too young to
//! be established. Their share of connections is apart from the strangers', so endpoint ids
//! that never sign in cannot fill it, and each account holds only its devices' worth of it.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

/// The most allocations the registry names at once; past it the least recently used goes.
pub(super) const MAX_ESTABLISHED_ACCOUNTS: usize = 65_536;
/// The most endpoints one allocation has named; past it its least recently used goes.
pub(super) const MAX_ESTABLISHED_ENDPOINTS_PER_ACCOUNT: usize = 8;
/// The most connections one allocation holds in the established lane at once.
pub(super) const MAX_ESTABLISHED_CONNECTIONS_PER_ACCOUNT: usize = 8;

#[derive(Default)]
struct Entry {
    /// Named endpoints, least recently used first.
    endpoints: Vec<[u8; 32]>,
    connections: usize,
    used: u64,
}

#[derive(Default)]
struct Registry {
    accounts: BTreeMap<[u8; 32], Entry>,
    owners: BTreeMap<[u8; 32], [u8; 32]>,
    tick: u64,
}

/// The most connections one signed-in allocation, not established yet, holds at once.
pub(super) const MAX_SIGNED_IN_CONNECTIONS_PER_ACCOUNT: usize = 8;

/// What a newly accepted connection is to the registry.
pub(super) enum Admission {
    /// Not an established allocation's endpoint: an ordinary (stranger-lane) connection.
    Ordinary,
    /// An established allocation's connection, counted until the guard drops.
    Established(ConnectionGuard),
    /// The allocation already holds its established connections; this one is closed.
    Full,
}

/// One live established connection of `account`.
pub(super) struct ConnectionGuard {
    registry: Arc<Mutex<Registry>>,
    pub(super) account: [u8; 32],
}
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let mut registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = registry.accounts.get_mut(&self.account) {
            entry.connections = entry.connections.saturating_sub(1);
        }
    }
}

/// Endpoints of established allocations, named to the router's known peers.
#[derive(Clone)]
pub(super) struct Established {
    known: Option<crate::KnownPeerEndpoints>,
    /// The router's group these endpoints are named in.
    group: crate::KnownPeerGroup,
    registry: Arc<Mutex<Registry>>,
    capacity: usize,
    connections: usize,
}
impl Default for Established {
    fn default() -> Self {
        Self {
            known: None,
            group: crate::KnownPeerGroup::Account,
            registry: Arc::default(),
            capacity: MAX_ESTABLISHED_ACCOUNTS,
            connections: MAX_ESTABLISHED_CONNECTIONS_PER_ACCOUNT,
        }
    }
}
impl Established {
    /// The accounts that signed in and are not established yet: the router's middle group.
    pub(super) fn signed_in() -> Self {
        Self {
            group: crate::KnownPeerGroup::Spaces,
            connections: MAX_SIGNED_IN_CONNECTIONS_PER_ACCOUNT,
            ..Self::default()
        }
    }

    pub(super) fn with_known(mut self, known: crate::KnownPeerEndpoints) -> Self {
        self.known = Some(known);
        self
    }

    #[cfg(test)]
    pub(super) fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self
    }

    /// Names `endpoint` for `account` once it authenticated, only while the store counts
    /// `account` as established (`established`).
    pub(super) fn note(
        &self,
        account: [u8; 32],
        endpoint: [u8; 32],
        established: impl Fn([u8; 32]) -> bool,
    ) {
        let Some(known) = &self.known else {
            return;
        };
        if !established(account) {
            return;
        }
        let mut forgotten = Vec::new();
        {
            let mut registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
            registry.tick += 1;
            let tick = registry.tick;
            if !registry.accounts.contains_key(&account) {
                // Past the cap: drop entries no longer established, then the least recently
                // used, never the newcomer.
                if registry.accounts.len() >= self.capacity {
                    let stale = registry
                        .accounts
                        .keys()
                        .copied()
                        .filter(|other| !established(*other))
                        .collect::<Vec<_>>();
                    for other in stale {
                        forgotten.extend(Self::drop_account(&mut registry, other));
                    }
                }
                if registry.accounts.len() >= self.capacity
                    && let Some(oldest) = registry
                        .accounts
                        .iter()
                        .filter(|(_, entry)| entry.connections == 0)
                        .min_by_key(|(_, entry)| entry.used)
                        .map(|(account, _)| *account)
                {
                    forgotten.extend(Self::drop_account(&mut registry, oldest));
                }
                if registry.accounts.len() >= self.capacity {
                    return;
                }
            }
            if let Some(previous) = registry.owners.insert(endpoint, account)
                && previous != account
                && let Some(entry) = registry.accounts.get_mut(&previous)
            {
                entry.endpoints.retain(|named| *named != endpoint);
            }
            let entry = registry.accounts.entry(account).or_default();
            entry.used = tick;
            entry.endpoints.retain(|named| *named != endpoint);
            entry.endpoints.push(endpoint);
            if entry.endpoints.len() > MAX_ESTABLISHED_ENDPOINTS_PER_ACCOUNT {
                let oldest = entry.endpoints.remove(0);
                registry.owners.remove(&oldest);
                forgotten.push(oldest);
            }
        }
        self.unname(known, forgotten);
        if let Ok(id) = iroh::EndpointId::from_bytes(&endpoint) {
            known.update(self.group, [], [id]);
        }
    }

    /// The registry's standing for a new connection from `endpoint`, checked again on use:
    /// an allocation the store no longer counts as established is forgotten, and one at
    /// its connection cap gets no further connection.
    pub(super) fn admit(
        &self,
        endpoint: [u8; 32],
        established: impl Fn([u8; 32]) -> bool,
    ) -> Admission {
        let Some(known) = &self.known else {
            return Admission::Ordinary;
        };
        let mut registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(account) = registry.owners.get(&endpoint).copied() else {
            return Admission::Ordinary;
        };
        if !established(account) {
            let forgotten = Self::drop_account(&mut registry, account);
            drop(registry);
            self.unname(known, forgotten);
            return Admission::Ordinary;
        }
        registry.tick += 1;
        let tick = registry.tick;
        let Some(entry) = registry.accounts.get_mut(&account) else {
            return Admission::Ordinary;
        };
        if entry.connections >= self.connections {
            return Admission::Full;
        }
        entry.connections += 1;
        entry.used = tick;
        Admission::Established(ConnectionGuard {
            registry: Arc::clone(&self.registry),
            account,
        })
    }

    fn drop_account(registry: &mut Registry, account: [u8; 32]) -> Vec<[u8; 32]> {
        let Some(entry) = registry.accounts.remove(&account) else {
            return Vec::new();
        };
        for endpoint in &entry.endpoints {
            registry.owners.remove(endpoint);
        }
        entry.endpoints
    }

    fn unname(&self, known: &crate::KnownPeerEndpoints, endpoints: Vec<[u8; 32]>) {
        let ids = endpoints
            .iter()
            .filter_map(|endpoint| iroh::EndpointId::from_bytes(endpoint).ok())
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            known.update(self.group, ids, []);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use std::collections::BTreeSet;

    fn endpoint(marker: u32) -> [u8; 32] {
        *iroh::SecretKey::from_bytes(blake3::hash(&marker.to_le_bytes()).as_bytes())
            .public()
            .as_bytes()
    }
    fn account(marker: u32) -> [u8; 32] {
        let mut bytes = [0xA0; 32];
        bytes[..4].copy_from_slice(&marker.to_be_bytes());
        bytes
    }
    fn is_known(known: &crate::KnownPeerEndpoints, marker: u32) -> bool {
        known.contains(&iroh::EndpointId::from_bytes(&endpoint(marker)).unwrap())
    }

    /// 256 fresh accounts the store does not count as established never take the known lane;
    /// an established user who authenticates afterwards does.
    #[test]
    fn unestablished_accounts_never_take_the_known_lane() {
        let known = crate::KnownPeerEndpoints::default();
        let established = Established::default()
            .with_known(known.clone())
            .with_capacity(64);
        let real = account(9_999);
        let is_established = |candidate: [u8; 32]| candidate == real;
        for marker in 0..256 {
            established.note(account(marker), endpoint(marker), is_established);
        }
        assert!((0..256).all(|marker| !is_known(&known, marker)));
        established.note(real, endpoint(9_999), is_established);
        assert!(is_known(&known, 9_999));
    }

    /// A signed-in account that is not established has the middle standing, apart from both
    /// strangers and established accounts, and at most its few connections.
    #[test]
    fn a_signed_in_young_account_has_its_own_lane_and_few_places_in_it() {
        let known = crate::KnownPeerEndpoints::default();
        let signed_in = Established::signed_in().with_known(known.clone());
        let id = iroh::EndpointId::from_bytes(&endpoint(1)).unwrap();
        assert_eq!(known.standing(&id), crate::PeerStanding::Stranger);
        signed_in.note(account(1), endpoint(1), |_| true);
        assert_eq!(known.standing(&id), crate::PeerStanding::SpaceMember);
        let guards = (0..MAX_SIGNED_IN_CONNECTIONS_PER_ACCOUNT)
            .map(|_| match signed_in.admit(endpoint(1), |_| true) {
                Admission::Established(guard) => guard,
                _ => panic!("a signed-in connection"),
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            signed_in.admit(endpoint(1), |_| true),
            Admission::Full
        ));
        drop(guards);
        // Once established, the account's own lane counts.
        let established = Established::default().with_known(known.clone());
        established.note(account(1), endpoint(1), |_| true);
        assert_eq!(known.standing(&id), crate::PeerStanding::Account);
    }

    /// Accounts that squatted the registry and then stopped being established (reclaimed,
    /// uninstalled) are forgotten -- the router forgets their endpoints -- and a real user
    /// who authenticates after the squat is named.
    #[test]
    fn a_squat_never_keeps_a_real_user_out() {
        let known = crate::KnownPeerEndpoints::default();
        let established = Established::default()
            .with_known(known.clone())
            .with_capacity(16);
        let live = Mutex::new((0..16).map(account).collect::<BTreeSet<_>>());
        let is_established = |candidate: [u8; 32]| live.lock().unwrap().contains(&candidate);
        for marker in 0..16 {
            established.note(account(marker), endpoint(marker), is_established);
        }
        assert!((0..16).all(|marker| is_known(&known, marker)));
        // The squatters lose their standing; a real user authenticates.
        live.lock().unwrap().clear();
        let real = account(9_999);
        live.lock().unwrap().insert(real);
        established.note(real, endpoint(9_999), is_established);
        assert!(is_known(&known, 9_999), "the real user is named");
        assert!(
            (0..16).all(|marker| !is_known(&known, marker)),
            "the squatters are forgotten"
        );
        // Still established squatters at the cap give way, least recently used first.
        let full = Established::default()
            .with_known(known.clone())
            .with_capacity(16);
        let everyone = |_: [u8; 32]| true;
        for marker in 100..116 {
            full.note(account(marker), endpoint(marker), everyone);
        }
        full.note(real, endpoint(9_998), everyone);
        assert!(is_known(&known, 9_998));
        assert!(!is_known(&known, 100), "the least recently used gives way");
    }

    /// One allocation holds at most its established connections at once; a closed one
    /// frees its place, and an allocation that lost its standing is forgotten on use.
    #[test]
    fn established_connections_are_bounded_per_account_and_rechecked_on_use() {
        let known = crate::KnownPeerEndpoints::default();
        let established = Established::default().with_known(known.clone());
        let owner = account(1);
        let standing = Mutex::new(true);
        let is_established = |_: [u8; 32]| *standing.lock().unwrap();
        established.note(owner, endpoint(1), is_established);
        let guards = (0..MAX_ESTABLISHED_CONNECTIONS_PER_ACCOUNT)
            .map(|_| match established.admit(endpoint(1), is_established) {
                Admission::Established(guard) => guard,
                _ => panic!("an established connection"),
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            established.admit(endpoint(1), is_established),
            Admission::Full
        ));
        drop(guards);
        assert!(matches!(
            established.admit(endpoint(1), is_established),
            Admission::Established(_)
        ));
        *standing.lock().unwrap() = false;
        assert!(matches!(
            established.admit(endpoint(1), is_established),
            Admission::Ordinary
        ));
        assert!(!is_known(&known, 1), "the router forgets it too");
    }
}
