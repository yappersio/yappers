//! A sampling heap profiler for the bot binary (`mem-profile` feature, which
//! only a memory run turns on): [`Profiler`] wraps the system allocator,
//! counts the live bytes and allocations of the whole process, and samples
//! about one allocation per `YAPPERS_MEM_SAMPLE_KIB` KiB allocated (512 by
//! default, 0 turns sampling off) with its stack.
//!
//! - A sampled allocation stands for `max(size, interval)` bytes, as a
//!   byte-countdown sampler's estimate does, and is kept in a fixed table of
//!   [`SLOTS`] pointers (a static array: the table never allocates), so its
//!   free takes it out again. A full table drops the sample and counts it.
//! - Its stack is captured at once (`Backtrace::force_capture`, frame
//!   addresses only) and resolved to symbol names only when a report finds
//!   it still live: most sampled allocations are freed long before, and
//!   never pay for resolution. A resolved stack becomes a short signature
//!   ([`signature`]: the top [`DEPTH`] frames past std, core, alloc and the
//!   profiler) interned in a bounded table.
//! - The profiler's own work allocates through the system allocator with a
//!   per-thread flag set, so it never samples itself or re-enters.
//! - [`report`] aggregates the live samples by signature (the top
//!   [`TOP_SITES`]); the bot answers it in `perf_stats` and writes it to
//!   `mem-profile.json` in its work directory every minute and at the end.
//!
//! - A sample's capture takes std's backtrace lock, which an error capturing
//!   its own backtrace (anyhow, `std::backtrace::Backtrace::capture`) holds
//!   while it allocates: the orchestrator turns those off in a profiled
//!   bot's environment (`RUST_LIB_BACKTRACE=0`; panics still print theirs).
//!
//! Cost: two relaxed atomic adds per allocation and free, a countdown in a
//! thread-local, and a probe of the pointer table per free while any sample
//! is live (one or two loads at its low load; each report empties the slots
//! of removed samples, so probes stay short). A sample costs one stack
//! capture (tens of microseconds, under std's backtrace lock); a report
//! resolves each live sample's stack once (about a millisecond each, a few
//! hundred live samples on a 300 MB heap at 512 KiB), outside the capture
//! table, so samples go on meanwhile. The tables take about 1.6 MB of static
//! memory and at most [`MAX_CAPTURES`] unresolved stacks.

use std::{
    alloc::{GlobalAlloc, Layout},
    backtrace::Backtrace,
    cell::Cell,
    collections::BTreeMap,
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
};

use serde_json::{Value, json};

/// Pointer table slots (a power of two).
pub const SLOTS: usize = 1 << 16;
/// How far a probe looks for a free slot or its pointer.
const MAX_PROBE: usize = 64;
/// Frames a signature keeps.
pub const DEPTH: usize = 8;
/// Signatures a report lists.
pub const TOP_SITES: usize = 30;
/// Distinct signatures kept; the rest count as one.
const MAX_STACKS: usize = 4_096;
/// Unresolved stacks kept at once; past it a sample is dropped.
pub const MAX_CAPTURES: usize = 4_096;
/// The environment variable that sets the sampling interval in KiB.
pub const SAMPLE_KIB_ENV: &str = "YAPPERS_MEM_SAMPLE_KIB";
const DEFAULT_SAMPLE_KIB: u64 = 512;

const EMPTY: usize = 0;
const TOMBSTONE: usize = 1;
/// A slot's stack with this bit set is an unresolved capture's index.
const CAPTURE: u32 = 1 << 31;
/// The stack id every signature past [`MAX_STACKS`] shares.
const OTHER_STACKS: u32 = 0;

static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
/// The sampling interval in bytes; 0 until [`start`] (and while off).
static SAMPLE_BYTES: AtomicU64 = AtomicU64::new(0);
static TRACKED: AtomicUsize = AtomicUsize::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

struct Slot {
    ptr: AtomicUsize,
    weight: AtomicU64,
    stack: AtomicU32,
}

static TABLE: [Slot; SLOTS] = [const {
    Slot {
        ptr: AtomicUsize::new(EMPTY),
        weight: AtomicU64::new(0),
        stack: AtomicU32::new(0),
    }
}; SLOTS];

/// The unresolved stacks, by index, with the free indexes.
struct Captures {
    stacks: Vec<Option<Backtrace>>,
    free: Vec<u32>,
}

static CAPTURES: Mutex<Captures> = Mutex::new(Captures {
    stacks: Vec::new(),
    free: Vec::new(),
});

/// The interned signatures: their ids and, by id, their frames.
struct Stacks {
    ids: BTreeMap<String, u32>,
    frames: Vec<Vec<String>>,
}

static STACKS: Mutex<Stacks> = Mutex::new(Stacks {
    ids: BTreeMap::new(),
    frames: Vec::new(),
});

/// One report at a time.
static REPORTING: Mutex<()> = Mutex::new(());

thread_local! {
    static COUNTDOWN: Cell<i64> = const { Cell::new(0) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` with this thread's profiler flag set, so what it allocates is
/// neither sampled nor re-enters; `None` when the flag was set already (or
/// the thread is ending).
fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    let entered = BUSY.try_with(|busy| !busy.replace(true)).unwrap_or(false);
    if !entered {
        return None;
    }
    let value = work();
    let _ = BUSY.try_with(|busy| busy.set(false));
    Some(value)
}

/// Runs `work` without sampling on this thread: code that holds std's
/// backtrace lock while it allocates (the panic hook's backtrace) must not
/// sample, whose capture takes the same lock.
pub fn without_sampling<T>(work: impl FnOnce() -> T) -> T {
    let entered = BUSY.try_with(|busy| !busy.replace(true)).unwrap_or(false);
    let value = work();
    if entered {
        let _ = BUSY.try_with(|busy| busy.set(false));
    }
    value
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn home(ptr: usize) -> usize {
    // Fibonacci hashing of the address without its alignment bits.
    ((ptr >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as usize)) & (SLOTS - 1)
}

fn insert(ptr: usize, weight: u64, stack: u32) -> bool {
    let start = home(ptr);
    for probe in 0..MAX_PROBE {
        let slot = &TABLE[(start + probe) & (SLOTS - 1)];
        let current = slot.ptr.load(Ordering::Acquire);
        if (current == EMPTY || current == TOMBSTONE)
            && slot
                .ptr
                .compare_exchange(current, ptr, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            slot.stack.store(stack, Ordering::Release);
            slot.weight.store(weight, Ordering::Release);
            TRACKED.fetch_add(1, Ordering::AcqRel);
            return true;
        }
    }
    false
}

/// Takes `ptr` out of the table if it was sampled, freeing its unresolved
/// stack when the capture table is free to take.
fn remove(ptr: usize) {
    if TRACKED.load(Ordering::Acquire) == 0 {
        return;
    }
    let start = home(ptr);
    for probe in 0..MAX_PROBE {
        let slot = &TABLE[(start + probe) & (SLOTS - 1)];
        let current = slot.ptr.load(Ordering::Acquire);
        if current == EMPTY {
            return;
        }
        if current == ptr {
            slot.weight.store(0, Ordering::Release);
            let stack = slot.stack.swap(OTHER_STACKS, Ordering::AcqRel);
            slot.ptr.store(TOMBSTONE, Ordering::Release);
            TRACKED.fetch_sub(1, Ordering::AcqRel);
            if stack & CAPTURE != 0 {
                release_capture(stack & !CAPTURE);
            }
            return;
        }
    }
}

fn release_capture(index: u32) {
    // A thread that holds the table already (a report resolving) leaves the
    // capture to the report's sweep.
    let Ok(mut captures) = CAPTURES.try_lock() else {
        return;
    };
    let _ = guarded(|| {
        if let Some(stack) = captures.stacks.get_mut(index as usize)
            && stack.take().is_some()
        {
            captures.free.push(index);
        }
    });
}

fn sample(ptr: usize, size: u64, every: u64) {
    let _ = guarded(|| {
        let capture = Backtrace::force_capture();
        // A report holding the table drops the sample rather than stall the
        // allocating thread for its whole resolution.
        let Ok(mut captures) = CAPTURES.try_lock() else {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let index = if let Some(index) = captures.free.pop() {
            captures.stacks[index as usize] = Some(capture);
            index
        } else if captures.stacks.len() < MAX_CAPTURES {
            captures.stacks.push(Some(capture));
            u32::try_from(captures.stacks.len() - 1).unwrap_or(0)
        } else {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if !insert(ptr, size.max(every), CAPTURE | index) {
            captures.stacks[index as usize] = None;
            captures.free.push(index);
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    });
}

fn allocated(ptr: *mut u8, size: usize) {
    if ptr.is_null() {
        return;
    }
    let size = size as u64;
    LIVE_BYTES.fetch_add(size, Ordering::Relaxed);
    LIVE_ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    ALLOCATED_BYTES.fetch_add(size, Ordering::Relaxed);
    let every = SAMPLE_BYTES.load(Ordering::Relaxed);
    if every == 0 {
        return;
    }
    let due = COUNTDOWN
        .try_with(|countdown| {
            let left = countdown.get() - i64::try_from(size).unwrap_or(i64::MAX);
            if left > 0 {
                countdown.set(left);
                false
            } else {
                countdown.set(i64::try_from(every).unwrap_or(i64::MAX));
                true
            }
        })
        .unwrap_or(false);
    if due {
        sample(ptr as usize, size, every);
    }
}

fn freed(ptr: *mut u8, size: usize) {
    LIVE_BYTES.fetch_sub(size as u64, Ordering::Relaxed);
    LIVE_ALLOCATIONS.fetch_sub(1, Ordering::Relaxed);
    remove(ptr as usize);
}

/// The allocator the profiler counts: the system's, or mimalloc with `mimalloc`.
#[cfg(not(feature = "mimalloc"))]
const INNER: std::alloc::System = std::alloc::System;
#[cfg(feature = "mimalloc")]
const INNER: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The system allocator (mimalloc with `mimalloc`), counted and sampled (see
/// the module doc).
pub struct Profiler;

// SAFETY: every call goes to `INNER` with the caller's own layout and
// pointer; the counting around it neither touches the memory nor fails.
unsafe impl GlobalAlloc for Profiler {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let ptr = unsafe { INNER.alloc(layout) };
        allocated(ptr, layout.size());
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let ptr = unsafe { INNER.alloc_zeroed(layout) };
        allocated(ptr, layout.size());
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        freed(ptr, layout.size());
        // SAFETY: the caller's contract, passed on.
        unsafe { INNER.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let moved = unsafe { INNER.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            freed(ptr, layout.size());
            allocated(moved, new_size);
        }
        moved
    }
}

/// Starts sampling at `YAPPERS_MEM_SAMPLE_KIB` (512 KiB unless set; 0 keeps
/// it off) and writes a report to `path` every minute.
pub fn start(path: std::path::PathBuf) {
    let kib = std::env::var(SAMPLE_KIB_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_SAMPLE_KIB);
    SAMPLE_BYTES.store(kib.saturating_mul(1_024), Ordering::Relaxed);
    if kib == 0 {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("mem-profile".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                write(&path);
            }
        });
}

/// Writes [`report`] to `path`.
pub fn write(path: &Path) {
    let report = report();
    if let Ok(bytes) = serde_json::to_vec_pretty(&report) {
        let _ = std::fs::write(path, bytes);
    }
}

/// The interned id of `frames`.
fn intern(frames: Vec<String>) -> u32 {
    let key = frames.join(" <- ");
    let mut stacks = lock(&STACKS);
    if stacks.frames.is_empty() {
        stacks.frames.push(vec!["(other stacks)".to_owned()]);
    }
    if let Some(id) = stacks.ids.get(&key) {
        return *id;
    }
    if stacks.frames.len() >= MAX_STACKS {
        return OTHER_STACKS;
    }
    let id = u32::try_from(stacks.frames.len()).unwrap_or(OTHER_STACKS);
    stacks.frames.push(frames);
    stacks.ids.insert(key, id);
    id
}

/// Turns every tombstone that ends its probe run back into an empty slot, so
/// frees stop probing past samples removed long ago. Only while no sample
/// inserts (under [`CAPTURES`]): an insert takes the first free slot of its
/// probe, so no live sample lies past an empty slot from its home, and a
/// tombstone just before an empty slot is on no live sample's probe. Walking
/// the ring backwards twice clears whole runs, wrapped ones included.
fn clear_tombstones() {
    for step in 0..2 * SLOTS {
        let index = SLOTS - 1 - (step & (SLOTS - 1));
        if TABLE[(index + 1) & (SLOTS - 1)].ptr.load(Ordering::Acquire) == EMPTY {
            let _ = TABLE[index].ptr.compare_exchange(
                TOMBSTONE,
                EMPTY,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
}

/// Resolves every live sample's stack still unresolved, frees the captures
/// no live sample holds, clears the table's tombstones, and answers the live
/// samples' weight and count by stack id. The captures to resolve are taken
/// out of [`CAPTURES`] first, so samples go on while they resolve.
fn live_by_stack() -> BTreeMap<u32, (u64, u64)> {
    let pending: Vec<(u32, Backtrace)> = {
        let mut captures = lock(&CAPTURES);
        // No sample inserts while this holds the captures.
        clear_tombstones();
        let mut pending = Vec::new();
        for slot in &TABLE {
            let ptr = slot.ptr.load(Ordering::Acquire);
            let stack = slot.stack.load(Ordering::Acquire);
            if ptr == EMPTY || ptr == TOMBSTONE || stack & CAPTURE == 0 {
                continue;
            }
            let index = stack & !CAPTURE;
            if let Some(capture) = captures
                .stacks
                .get_mut(index as usize)
                .and_then(Option::take)
            {
                pending.push((index, capture));
            }
        }
        // A capture no live sample names (its allocation freed while a
        // report held the table) is free. The pending ones are not, until
        // they are resolved: no sample takes their index meanwhile.
        let captures = &mut *captures;
        for (index, stack) in captures.stacks.iter_mut().enumerate() {
            if stack.take().is_some() {
                captures.free.push(u32::try_from(index).unwrap_or(u32::MAX));
            }
        }
        pending
    };
    let resolved: BTreeMap<u32, u32> = pending
        .into_iter()
        .map(|(index, capture)| (index, intern(signature(&capture.to_string(), DEPTH))))
        .collect();
    let mut live: BTreeMap<u32, (u64, u64)> = BTreeMap::new();
    for slot in &TABLE {
        let ptr = slot.ptr.load(Ordering::Acquire);
        if ptr == EMPTY || ptr == TOMBSTONE {
            continue;
        }
        let mut stack = slot.stack.load(Ordering::Acquire);
        if stack & CAPTURE != 0 {
            // A sample taken since the captures were read waits for the next
            // report.
            let Some(&id) = resolved.get(&(stack & !CAPTURE)) else {
                continue;
            };
            if slot
                .stack
                .compare_exchange(stack, id, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                continue;
            }
            stack = id;
        }
        let weight = slot.weight.load(Ordering::Acquire);
        if slot.ptr.load(Ordering::Acquire) == ptr && weight > 0 {
            let entry = live.entry(stack).or_default();
            entry.0 += weight;
            entry.1 += 1;
        }
    }
    lock(&CAPTURES).free.extend(resolved.keys().copied());
    live
}

/// What the process holds: its live heap and allocations, what it allocated
/// in all, and the live samples by signature, the most bytes first.
#[must_use]
pub fn report() -> Value {
    guarded(|| {
        let _one = lock(&REPORTING);
        let live = live_by_stack();
        let stacks = lock(&STACKS);
        let sites: Vec<(Vec<String>, u64, u64)> = live
            .into_iter()
            .map(|(id, (bytes, samples))| {
                let frames = stacks
                    .frames
                    .get(id as usize)
                    .cloned()
                    .unwrap_or_else(|| vec!["(other stacks)".to_owned()]);
                (frames, bytes, samples)
            })
            .collect();
        drop(stacks);
        let sampled: u64 = sites.iter().map(|(_, bytes, _)| bytes).sum();
        json!({
            "liveBytes": LIVE_BYTES.load(Ordering::Relaxed),
            "liveAllocations": LIVE_ALLOCATIONS.load(Ordering::Relaxed),
            "allocatedBytes": ALLOCATED_BYTES.load(Ordering::Relaxed),
            "sampleBytes": SAMPLE_BYTES.load(Ordering::Relaxed),
            "sampledLiveBytes": sampled,
            "droppedSamples": DROPPED.load(Ordering::Relaxed),
            "sites": top_sites(sites, TOP_SITES),
        })
    })
    .unwrap_or(Value::Null)
}

/// The `top` sites with the most live bytes, each as its signature, frames,
/// bytes and samples.
#[must_use]
pub fn top_sites(mut sites: Vec<(Vec<String>, u64, u64)>, top: usize) -> Value {
    sites.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Value::Array(
        sites
            .into_iter()
            .take(top)
            .map(|(frames, bytes, samples)| {
                json!({
                    "signature": frames.join(" <- "),
                    "frames": frames,
                    "liveBytes": bytes,
                    "samples": samples,
                })
            })
            .collect(),
    )
}

/// Frame name prefixes a signature skips: the standard library, the
/// allocator plumbing and this profiler.
const SKIPPED: [&str; 14] = [
    "std::",
    "<std::",
    "core::",
    "<core::",
    "alloc::",
    "<alloc::",
    "hashbrown::",
    "<hashbrown::",
    "__rust",
    "__rdl",
    "rust_",
    "yappers_swarm::bot::mem_profile",
    "<yappers_swarm::bot::mem_profile",
    "<unknown>",
];

/// The top `depth` frames of a resolved backtrace (`Backtrace`'s display,
/// one `N: name` line per frame), without their hash suffixes and past the
/// frames [`SKIPPED`] names.
#[must_use]
pub fn signature(trace: &str, depth: usize) -> Vec<String> {
    trace
        .lines()
        .filter_map(|line| {
            let (number, name) = line.trim().split_once(": ")?;
            number.parse::<u32>().ok()?;
            Some(strip_hash(name.trim()))
        })
        .filter(|name| !SKIPPED.iter().any(|prefix| name.starts_with(*prefix)))
        .take(depth)
        .map(str::to_owned)
        .collect()
}

/// `name` without a trailing `::h` and 16 hex digits.
fn strip_hash(name: &str) -> &str {
    match name.rsplit_once("::h") {
        Some((head, hash))
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            head
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_keeps_the_callers_past_std_and_hashes() {
        let trace = "   0: std::backtrace_rs::backtrace::trace_unsynchronized\n\
             \x20            at /rustc/library/std/src/backtrace.rs:331\n\
             \x20  1: std::backtrace::Backtrace::force_capture\n\
             \x20  2: yappers_swarm::bot::mem_profile::sample::h0123456789abcdef\n\
             \x20  3: alloc::raw_vec::RawVec<T,A>::grow_one\n\
             \x20  4: <hashbrown::raw::RawTable<T> as core::clone::Clone>::clone\n\
             \x20  5: redb::tree_store::page_store::cached_file::PagedCachedFile::read::h00112233aabbccdd\n\
             \x20            at src/cached_file.rs:9\n\
             \x20  6: hub_app::scoped_room::admission::admit\n\
             \x20  7: tokio::runtime::task::harness::poll\n";
        assert_eq!(
            signature(trace, 2),
            vec![
                "redb::tree_store::page_store::cached_file::PagedCachedFile::read",
                "hub_app::scoped_room::admission::admit",
            ]
        );
        assert_eq!(signature(trace, 8).len(), 3);
        assert_eq!(strip_hash("a::b::hxyz"), "a::b::hxyz");
    }

    #[test]
    fn top_sites_rank_by_live_bytes() {
        let sites = vec![
            (vec!["a".to_owned()], 10, 1),
            (vec!["b".to_owned(), "c".to_owned()], 30, 2),
            (vec!["d".to_owned()], 20, 1),
        ];
        let top = top_sites(sites, 2);
        assert_eq!(top.as_array().unwrap().len(), 2);
        assert_eq!(top[0]["signature"], "b <- c");
        assert_eq!(top[0]["liveBytes"], 30);
        assert_eq!(top[1]["signature"], "d");
    }

    /// The tests that use the shared pointer table, one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// A report's sweep empties the slots of removed samples once no live
    /// sample lies past them, and leaves one that a live sample's probe
    /// passes.
    #[test]
    fn removed_samples_slots_are_emptied_once_no_probe_passes_them() {
        let _serial = lock(&SERIAL);
        // Two fake addresses with the same home: the second lies one past it.
        let first = 0x1000_0010_usize;
        let second = first + (1 << 20);
        let start = home(first);
        assert_eq!(home(second), start);
        let slot = |offset: usize| {
            TABLE[(start + offset) & (SLOTS - 1)]
                .ptr
                .load(Ordering::Acquire)
        };
        // No sample inserts meanwhile, as in a report.
        let _captures = lock(&CAPTURES);
        assert!(insert(first, 1, OTHER_STACKS) && insert(second, 1, OTHER_STACKS));
        assert_eq!((slot(0), slot(1)), (first, second));
        remove(first);
        clear_tombstones();
        assert_eq!(
            slot(0),
            TOMBSTONE,
            "the live second sample's probe passes it"
        );
        remove(second);
        clear_tombstones();
        assert_eq!((slot(0), slot(1)), (EMPTY, EMPTY));
    }

    #[test]
    fn the_allocator_counts_and_tracks_a_sample_until_its_free() {
        let _serial = lock(&SERIAL);
        let layout = Layout::from_size_align(4 * 1_024 * 1_024, 16).unwrap();
        SAMPLE_BYTES.store(1_024, Ordering::Relaxed);
        let before = LIVE_BYTES.load(Ordering::Relaxed);
        // SAFETY: a fresh, non-zero layout, freed below with the same one.
        let ptr = unsafe { Profiler.alloc(layout) };
        assert!(!ptr.is_null());
        assert!(LIVE_BYTES.load(Ordering::Relaxed) >= before + 4 * 1_024 * 1_024);
        // An allocation past the interval is sampled at its own size.
        let tracked = TABLE.iter().any(|slot| {
            slot.ptr.load(Ordering::Acquire) == ptr as usize
                && slot.weight.load(Ordering::Acquire) == 4 * 1_024 * 1_024
        });
        assert!(tracked, "the large allocation was sampled");
        let report = report();
        assert!(report["sampledLiveBytes"].as_u64().unwrap() >= 4 * 1_024 * 1_024);
        // SAFETY: allocated above with this layout.
        unsafe { Profiler.dealloc(ptr, layout) };
        assert!(
            !TABLE
                .iter()
                .any(|slot| slot.ptr.load(Ordering::Acquire) == ptr as usize),
            "its free took it out"
        );
    }
}
