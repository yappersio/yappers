//! What each judgment read, by watch, indexed so a change visits only the
//! readers it can affect (round 12).
//!
//! A reader reads a watch whole, or only through sites that ignore some of
//! the bucket's records ([`Unseen`]). The two kinds of unseen-only read the
//! rules record are kept apart from the whole reads:
//!
//! - a read that weighs only the records the reader had *not* seen on a
//!   subject ([`Unseen::SeenOn`]) is kept by subject, then by the reader's
//!   chain and sequence. A changed record ignores such a reader exactly when
//!   it had seen the reader there ([`super::subject::dominates`]): on a chain
//!   no fork touches, when its clock for the subject holds the reader's
//!   sequence. So the readers a change can affect are, per chain, those
//!   above its clock's entry: a range, and the ignored readers below it are
//!   counted, never visited;
//! - a read that weighs only denials outside its frontier
//!   ([`Unseen::DenialsOutsideFrontier`]) is kept alone: a change to a record
//!   that is no denial affects none of them;
//! - a read through both tests at once (a join's denials and its live
//!   incarnations, on the member subject) is kept with the first kind,
//!   marked: a change that is no denial ignores it exactly as the first kind
//!   says; a denial ignores it when it also lies inside the denial's
//!   frontier, which on a linear chain is a prefix by sequence too
//!   ([`super::graph::Graph::inside_up_to`]).
//!
//! Every other read -- whole, or through several tests -- is asked one
//! reader at a time, as before.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    graph::{NodeId, Watch},
    rules::Unseen,
    subject::SubjectId,
};

/// One chain's readers of a subject, by sequence.
pub(super) type ChainReaders = BTreeSet<(u64, NodeId)>;

/// The readers of one watch that read it only through a [`Unseen::SeenOn`]
/// test, by subject -- and whether they also weigh denials outside their
/// frontier -- then by chain.
pub(super) type SeenReaders = BTreeMap<(SubjectId, bool), BTreeMap<usize, ChainReaders>>;

/// What each judgment read, by watch (see the module documentation).
#[derive(Default)]
pub(super) struct Readers {
    /// Readers of a watch asked one at a time: whole reads, and reads
    /// through several tests.
    whole: BTreeMap<Watch, BTreeSet<NodeId>>,
    /// Readers that weigh only denials outside their frontier.
    denials: BTreeMap<Watch, BTreeSet<NodeId>>,
    /// Readers that weigh only what they had not seen on one subject.
    seen: BTreeMap<Watch, SeenReaders>,
}

/// How one reader read one watch.
enum Kind {
    Whole,
    Denials,
    Seen(SubjectId, bool),
}

/// The kind of `watch`'s read among `unseen`, the reader's unseen-only
/// reads sorted by watch.
fn kind(unseen: &[(Watch, Box<[Unseen]>)], watch: &Watch) -> Kind {
    let Ok(at) = unseen.binary_search_by(|(read, _)| read.cmp(watch)) else {
        return Kind::Whole;
    };
    match &*unseen[at].1 {
        [Unseen::DenialsOutsideFrontier] => Kind::Denials,
        [Unseen::SeenOn(subject)] => Kind::Seen(*subject, false),
        [Unseen::SeenOn(subject), Unseen::DenialsOutsideFrontier]
        | [Unseen::DenialsOutsideFrontier, Unseen::SeenOn(subject)] => Kind::Seen(*subject, true),
        _ => Kind::Whole,
    }
}

impl Readers {
    /// Adds `reader`, on `chain` at `seq`, as a reader of each of `watches`,
    /// read as `unseen` says.
    pub(super) fn add(
        &mut self,
        reader: NodeId,
        (chain, seq): (usize, u64),
        watches: &[Watch],
        unseen: &[(Watch, Box<[Unseen]>)],
    ) {
        for watch in watches {
            match kind(unseen, watch) {
                Kind::Whole => {
                    self.whole.entry(*watch).or_default().insert(reader);
                }
                Kind::Denials => {
                    self.denials.entry(*watch).or_default().insert(reader);
                }
                Kind::Seen(subject, denials) => {
                    self.seen
                        .entry(*watch)
                        .or_default()
                        .entry((subject, denials))
                        .or_default()
                        .entry(chain)
                        .or_default()
                        .insert((seq, reader));
                }
            }
        }
    }

    /// Takes `reader` out of what [`Self::add`] put it in.
    pub(super) fn remove(
        &mut self,
        reader: NodeId,
        (chain, seq): (usize, u64),
        watches: &[Watch],
        unseen: &[(Watch, Box<[Unseen]>)],
    ) {
        for watch in watches {
            match kind(unseen, watch) {
                Kind::Whole => drop_from(&mut self.whole, watch, &reader),
                Kind::Denials => drop_from(&mut self.denials, watch, &reader),
                Kind::Seen(subject, denials) => {
                    let Some(subjects) = self.seen.get_mut(watch) else {
                        continue;
                    };
                    let key = (subject, denials);
                    if let Some(chains) = subjects.get_mut(&key) {
                        if let Some(readers) = chains.get_mut(&chain) {
                            readers.remove(&(seq, reader));
                            if readers.is_empty() {
                                chains.remove(&chain);
                            }
                        }
                        if chains.is_empty() {
                            subjects.remove(&key);
                        }
                    }
                    if subjects.is_empty() {
                        self.seen.remove(watch);
                    }
                }
            }
        }
    }

    /// The readers of `watch` asked one at a time.
    pub(super) fn whole(&self, watch: &Watch) -> impl Iterator<Item = NodeId> + '_ {
        self.whole.get(watch).into_iter().flatten().copied()
    }

    /// The readers of `watch` that weigh only denials outside their frontier.
    pub(super) fn denials(&self, watch: &Watch) -> Option<&BTreeSet<NodeId>> {
        self.denials.get(watch)
    }

    /// The readers of `watch` that weigh only what they had not seen on one
    /// subject.
    pub(super) fn seen(&self, watch: &Watch) -> Option<&SeenReaders> {
        self.seen.get(watch)
    }

    /// Every reader of `watch`, of any kind.
    pub(super) fn every(&self, watch: &Watch) -> BTreeSet<NodeId> {
        let mut every: BTreeSet<NodeId> = self.whole(watch).collect();
        every.extend(self.denials(watch).into_iter().flatten().copied());
        every.extend(
            self.seen(watch)
                .into_iter()
                .flat_map(BTreeMap::values)
                .flat_map(BTreeMap::values)
                .flatten()
                .map(|(_, reader)| *reader),
        );
        every
    }
}

/// Takes `reader` out of `map[watch]`, dropping an emptied entry.
fn drop_from(map: &mut BTreeMap<Watch, BTreeSet<NodeId>>, watch: &Watch, reader: &NodeId) {
    if let Some(readers) = map.get_mut(watch) {
        readers.remove(reader);
        if readers.is_empty() {
            map.remove(watch);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: a change visits the readers through the index. Off, it
    /// walks every reader of each watch it touches and asks each whether
    /// its reads ignore the change, as before round 12, so the measurement
    /// takes its before numbers from the same build.
    static READER_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Test-only: whether a change visits its readers through the index.
#[cfg(test)]
pub(super) fn reader_index() -> bool {
    READER_INDEX.with(std::cell::Cell::get)
}

/// Test-only guard that restores the reader index on drop.
#[cfg(test)]
pub(crate) struct ReaderIndexGuard(bool);

#[cfg(test)]
impl Drop for ReaderIndexGuard {
    fn drop(&mut self) {
        READER_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: a change walks every reader while the guard lives.
#[cfg(test)]
pub(crate) fn without_reader_index() -> ReaderIndexGuard {
    READER_INDEX.with(|flag| ReaderIndexGuard(flag.replace(false)))
}

#[cfg(test)]
thread_local! {
    /// Test-only: how many readers changes visited on this thread.
    static READER_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: counts `count` readers a change visited.
#[cfg(test)]
pub(super) fn note_visits(count: usize) {
    READER_VISITS.with(|visits| visits.set(visits.get() + count as u64));
}

/// Test-only: how many readers changes visited on this thread.
#[cfg(test)]
pub(crate) fn reader_visits() -> u64 {
    READER_VISITS.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Test-only: the nanoseconds changes spent finding their readers on
    /// this thread.
    static DEPENDENTS_NANOS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: adds `nanos` spent finding a change's readers.
#[cfg(test)]
pub(super) fn note_dependents_nanos(nanos: u64) {
    DEPENDENTS_NANOS.with(|total| total.set(total.get() + nanos));
}

/// Test-only: the nanoseconds changes spent finding their readers on this
/// thread.
#[cfg(test)]
pub(crate) fn dependents_nanos() -> u64 {
    DEPENDENTS_NANOS.with(std::cell::Cell::get)
}
