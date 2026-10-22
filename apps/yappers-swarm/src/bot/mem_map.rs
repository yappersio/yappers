//! The bot process's own memory map (Windows; `null` elsewhere), read for
//! the bloat report's memory section (`perf_stats` with `memory`): where
//! the private commit the OS reports goes when the live Rust heap is a
//! fraction of it.
//!
//! - Heaps: every heap of the process (`GetProcessHeaps`) with what it
//!   holds allocated, committed and reserved (`HeapSummary`); committed but
//!   not allocated is what a heap keeps of freed blocks. The process heap
//!   (`GetProcessHeap`) is the one Rust's system allocator and the C
//!   runtime's `malloc` use.
//! - Each heap's regions (its segments) and the big blocks outside them
//!   (the ones it reserved on their own), from a walk under its lock
//!   (`HeapWalk`) of at most `WALK_ENTRIES` entries over all heaps: the
//!   lock stalls every thread that allocates meanwhile.
//! - Threads: this process's in a snapshot of every thread.
//! - The address space, one `VirtualQuery` walk from 0 to its end: the
//!   committed bytes by type (private, mapped, image) and the private ones
//!   by allocation (`AllocationBase`), each a heap's (it holds a heap region
//!   or big block), a thread stack's (it holds a guard page) or other; the
//!   `TOP_ALLOCATIONS` most committed are listed.
//!
//! The walks keep fixed tables only, and nothing allocates while a heap is
//! locked (an allocation on this thread would change the heap under its
//! walk). A thread stack is told by its guard page, not by the thread's own
//! stack limits (they need `NtQueryInformationThread` and the thread's
//! TEB): a stack committed to its end has no guard page left and counts as
//! other.

use serde_json::Value;

/// This process's memory map (see the module doc).
#[cfg(windows)]
pub fn report() -> Value {
    imp::report()
}

/// The memory map is read on Windows only.
#[cfg(not(windows))]
pub fn report() -> Value {
    Value::Null
}

#[cfg(windows)]
mod imp {
    use std::time::Instant;

    use serde_json::{Value, json};
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_NO_MORE_ITEMS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            Memory::{
                GetProcessHeap, GetProcessHeaps, HEAP_SUMMARY, HeapLock, HeapSummary, HeapUnlock,
                HeapWalk, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION,
                PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
                PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
                PROCESS_HEAP_ENTRY, VirtualQuery,
            },
            SystemServices::{PROCESS_HEAP_ENTRY_BUSY, PROCESS_HEAP_REGION},
            Threading::GetCurrentProcessId,
        },
    };

    /// Heaps the map lists, the most committed first.
    const TOP_HEAPS: usize = 8;
    /// Private allocations the map lists, the most committed first.
    pub const TOP_ALLOCATIONS: usize = 15;
    /// Heap entries one reading walks at most, over every heap.
    pub const WALK_ENTRIES: u32 = 400_000;
    /// Heap address ranges kept to tell a heap's allocations; more are only
    /// counted.
    const HEAP_RANGES: usize = 512;
    /// A busy heap block this big, outside the heap's regions, is one the
    /// heap reserved on its own.
    const BIG_BLOCK: u32 = 512 * 1_024;
    /// Address space regions one reading queries at most.
    const MAX_REGIONS: u32 = 1 << 20;

    /// The address ranges of every heap: its handle (its first segment
    /// starts there), the regions its walk met and the big blocks outside
    /// them.
    struct Ranges {
        items: [(usize, usize); HEAP_RANGES],
        len: usize,
        dropped: u32,
    }

    impl Ranges {
        fn push(&mut self, start: usize, bytes: usize) {
            if let Some(item) = self.items.get_mut(self.len) {
                *item = (start, start.saturating_add(bytes.max(1)));
                self.len += 1;
            } else {
                self.dropped += 1;
            }
        }

        /// Whether a heap range overlaps `start..end`.
        fn overlap(&self, start: usize, end: usize) -> bool {
            self.items[..self.len]
                .iter()
                .any(|&(from, to)| from < end && start < to)
        }
    }

    /// What the heap walks met.
    #[derive(Clone, Copy, Default)]
    struct Walk {
        entries: u32,
        regions: u32,
        big_blocks: u32,
        complete: bool,
    }

    /// Walks `heap` under its lock for at most `budget` entries, adding its
    /// regions and the big blocks outside them to `ranges`; `None` when it
    /// cannot be locked. Allocates nothing.
    fn walk(heap: HANDLE, budget: u32, ranges: &mut Ranges) -> Option<Walk> {
        // SAFETY: a heap handle of this process, unlocked below.
        if unsafe { HeapLock(heap) } == 0 {
            return None;
        }
        let mut walk = Walk::default();
        let mut entry = PROCESS_HEAP_ENTRY::default();
        let mut region = (0_usize, 0_usize);
        while walk.entries < budget {
            // SAFETY: `entry` is zeroed for the first call and the previous
            // call's answer after, as the walk requires; the heap is locked.
            if unsafe { HeapWalk(heap, &mut entry) } == 0 {
                // SAFETY: reads this thread's last error.
                walk.complete = unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS;
                break;
            }
            walk.entries += 1;
            let flags = u32::from(entry.wFlags);
            let start = entry.lpData.addr();
            let bytes = entry.cbData as usize;
            if flags & PROCESS_HEAP_REGION != 0 {
                walk.regions += 1;
                region = (start, start.saturating_add(bytes));
                ranges.push(start, bytes);
            } else if flags & PROCESS_HEAP_ENTRY_BUSY != 0
                && entry.cbData >= BIG_BLOCK
                && !(region.0..region.1).contains(&start)
            {
                walk.big_blocks += 1;
                ranges.push(start, bytes);
            }
        }
        // SAFETY: locked above.
        unsafe {
            HeapUnlock(heap);
        }
        Some(walk)
    }

    /// Every heap handle of this process.
    fn heap_handles() -> Vec<HANDLE> {
        // SAFETY: an empty buffer only asks for the count.
        let count = unsafe { GetProcessHeaps(0, std::ptr::null_mut()) };
        let mut handles: Vec<HANDLE> = vec![std::ptr::null_mut(); count as usize + 8];
        let capacity = u32::try_from(handles.len()).unwrap_or(u32::MAX);
        // SAFETY: `handles` holds `capacity` handles.
        let filled = unsafe { GetProcessHeaps(capacity, handles.as_mut_ptr()) };
        handles.truncate((filled as usize).min(handles.len()));
        handles
    }

    /// One heap's summary.
    #[derive(Clone, Copy)]
    struct Heap {
        handle: usize,
        process: bool,
        allocated: usize,
        committed: usize,
        reserved: usize,
    }

    impl Heap {
        fn read(handle: HANDLE, process: HANDLE) -> Option<Self> {
            let mut summary = HEAP_SUMMARY {
                cb: u32::try_from(std::mem::size_of::<HEAP_SUMMARY>()).unwrap_or(0),
                ..HEAP_SUMMARY::default()
            };
            // SAFETY: a heap handle of this process and a live, correctly
            // sized structure.
            let read = unsafe { HeapSummary(handle, 0, &mut summary) } != 0;
            read.then(|| Self {
                handle: handle.addr(),
                process: handle == process,
                allocated: summary.cbAllocated,
                committed: summary.cbCommitted,
                reserved: summary.cbReserved,
            })
        }

        fn json(&self) -> Value {
            json!({
                "handle": format!("{:#x}", self.handle),
                "process": self.process,
                "allocated": self.allocated,
                "committed": self.committed,
                "reserved": self.reserved,
            })
        }
    }

    /// This process's threads in a snapshot of every thread.
    fn threads(pid: u32) -> Option<u32> {
        // SAFETY: a snapshot handle, checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return None;
        }
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(0),
            ..THREADENTRY32::default()
        };
        let mut count = 0;
        // SAFETY: `entry` is a live, correctly sized structure.
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                count += 1;
            }
            // SAFETY: as above.
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        // SAFETY: the handle is ours.
        unsafe {
            CloseHandle(snapshot);
        }
        Some(count)
    }

    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    enum Kind {
        Heap,
        Stack,
        #[default]
        Other,
    }

    impl Kind {
        fn name(self) -> &'static str {
            match self {
                Self::Heap => "heap",
                Self::Stack => "stack",
                Self::Other => "other",
            }
        }
    }

    /// One private allocation (one `AllocationBase`) as the walk adds it up.
    #[derive(Clone, Copy, Default)]
    struct Allocation {
        base: usize,
        end: usize,
        committed: usize,
        regions: u32,
        guard: bool,
        /// Its biggest committed region's size and protection.
        biggest: usize,
        protect: u32,
        kind: Kind,
    }

    impl Allocation {
        fn json(&self) -> Value {
            json!({
                "base": format!("{:#x}", self.base),
                "kind": self.kind.name(),
                "committed": self.committed,
                "reserved": self.end.saturating_sub(self.base),
                "regions": self.regions,
                "protect": protection(self.protect),
            })
        }
    }

    /// A page protection's short name (`RW`, `RX`, ...), its modifiers left
    /// out.
    fn protection(protect: u32) -> &'static str {
        match protect & 0xff {
            PAGE_NOACCESS => "none",
            PAGE_READONLY => "R",
            PAGE_READWRITE => "RW",
            PAGE_WRITECOPY => "WC",
            PAGE_EXECUTE => "X",
            PAGE_EXECUTE_READ => "RX",
            PAGE_EXECUTE_READWRITE => "RWX",
            PAGE_EXECUTE_WRITECOPY => "WCX",
            _ => "?",
        }
    }

    /// The address space: committed bytes by type, the private allocations
    /// by kind, and the most committed of them.
    #[derive(Default)]
    struct Space {
        regions: u32,
        complete: bool,
        private: usize,
        mapped: usize,
        image: usize,
        allocations: u32,
        heap: usize,
        stacks: u32,
        stack: usize,
        top: [Allocation; TOP_ALLOCATIONS],
        top_len: usize,
    }

    impl Space {
        /// Counts `allocation` once its last region was read.
        fn add(&mut self, mut allocation: Allocation, heaps: &Ranges) {
            allocation.kind = if allocation.guard {
                Kind::Stack
            } else if heaps.overlap(allocation.base, allocation.end) {
                Kind::Heap
            } else {
                Kind::Other
            };
            self.allocations += 1;
            match allocation.kind {
                Kind::Heap => self.heap += allocation.committed,
                Kind::Stack => {
                    self.stacks += 1;
                    self.stack += allocation.committed;
                }
                Kind::Other => {}
            }
            if allocation.committed == 0 {
                return;
            }
            if let Some(slot) = self.top.get_mut(self.top_len) {
                *slot = allocation;
                self.top_len += 1;
            } else if let Some(smallest) = self.top.iter_mut().min_by_key(|kept| kept.committed)
                && smallest.committed < allocation.committed
            {
                *smallest = allocation;
            }
        }

        /// One walk over the whole address space, from 0 to the first
        /// address `VirtualQuery` refuses.
        fn walk(heaps: &Ranges) -> Self {
            let mut space = Self::default();
            let mut info = MEMORY_BASIC_INFORMATION::default();
            let mut current: Option<Allocation> = None;
            let mut address = 0_usize;
            while space.regions < MAX_REGIONS {
                // SAFETY: queries this process's own address space into a
                // live, correctly sized structure.
                let written = unsafe {
                    VirtualQuery(
                        std::ptr::without_provenance(address),
                        &mut info,
                        std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                    )
                };
                if written == 0 {
                    // Past the last user address.
                    space.complete = true;
                    break;
                }
                space.regions += 1;
                let start = info.BaseAddress.addr();
                let size = info.RegionSize;
                let committed = info.State == MEM_COMMIT;
                if committed {
                    match info.Type {
                        MEM_PRIVATE => space.private += size,
                        MEM_MAPPED => space.mapped += size,
                        MEM_IMAGE => space.image += size,
                        _ => {}
                    }
                }
                if info.Type == MEM_PRIVATE {
                    let base = info.AllocationBase.addr();
                    if let Some(done) = current.take_if(|allocation| allocation.base != base) {
                        space.add(done, heaps);
                    }
                    let allocation = current.get_or_insert(Allocation {
                        base,
                        ..Allocation::default()
                    });
                    allocation.end = start.saturating_add(size);
                    allocation.regions += 1;
                    if committed {
                        allocation.committed += size;
                        allocation.guard |= info.Protect & PAGE_GUARD != 0;
                        if size > allocation.biggest {
                            allocation.biggest = size;
                            allocation.protect = info.Protect;
                        }
                    }
                } else if let Some(done) = current.take() {
                    space.add(done, heaps);
                }
                match start.checked_add(size) {
                    Some(next) if next > address => address = next,
                    // A region that does not advance ends the walk short.
                    Some(_) => break,
                    None => {
                        space.complete = true;
                        break;
                    }
                }
            }
            if let Some(done) = current {
                space.add(done, heaps);
            }
            space
        }
    }

    pub fn report() -> Value {
        let started = Instant::now();
        // SAFETY: plain queries of this process.
        let (pid, process_heap) = unsafe { (GetCurrentProcessId(), GetProcessHeap()) };
        let handles = heap_handles();
        let mut ranges = Ranges {
            items: [(0, 0); HEAP_RANGES],
            len: 0,
            dropped: 0,
        };
        let mut heaps: Vec<Heap> = handles
            .iter()
            .filter_map(|&handle| Heap::read(handle, process_heap))
            .collect();
        let mut walked = Walk {
            complete: true,
            ..Walk::default()
        };
        for &handle in &handles {
            ranges.push(handle.addr(), 1);
            let budget = WALK_ENTRIES.saturating_sub(walked.entries);
            match walk(handle, budget, &mut ranges) {
                Some(walk) => {
                    walked.entries += walk.entries;
                    walked.regions += walk.regions;
                    walked.big_blocks += walk.big_blocks;
                    walked.complete &= walk.complete;
                }
                None => walked.complete = false,
            }
        }
        let threads = threads(pid);
        let space = Space::walk(&ranges);
        let mut top = space.top[..space.top_len].to_vec();
        top.sort_by(|a, b| b.committed.cmp(&a.committed));
        let process = heaps.iter().find(|heap| heap.process).map(Heap::json);
        let (allocated, committed, reserved) =
            heaps
                .iter()
                .fold((0, 0, 0), |(allocated, committed, reserved), heap| {
                    (
                        allocated + heap.allocated,
                        committed + heap.committed,
                        reserved + heap.reserved,
                    )
                });
        heaps.sort_by(|a, b| b.committed.cmp(&a.committed));
        json!({
            "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "heaps": {
                "count": handles.len(),
                "allocated": allocated,
                "committed": committed,
                "reserved": reserved,
                "process": process,
                "top": heaps.iter().take(TOP_HEAPS).map(Heap::json).collect::<Vec<_>>(),
                "walk": {
                    "entries": walked.entries,
                    "regions": walked.regions,
                    "bigBlocks": walked.big_blocks,
                    "droppedRanges": ranges.dropped,
                    "complete": walked.complete,
                },
            },
            "threads": threads,
            "regions": space.regions,
            "complete": space.complete,
            "private": {
                "allocations": space.allocations,
                "committed": space.private,
                "heap": space.heap,
            },
            "stacks": {
                "allocations": space.stacks,
                "committed": space.stack,
            },
            "mapped": space.mapped,
            "image": space.image,
            "top": top.iter().map(Allocation::json).collect::<Vec<_>>(),
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_map_reads_this_process() {
        // A block the process heap reserves on its own, live while it reads.
        let block = std::hint::black_box(vec![1_u8; 64 << 20]);
        let map = report();
        let number = |value: &Value| value.as_u64().unwrap_or(0);
        assert!(number(&map["heaps"]["count"]) >= 1, "{map}");
        assert!(map["heaps"]["process"].is_object(), "{map}");
        assert!(number(&map["heaps"]["committed"]) > 0, "{map}");
        assert!(number(&map["threads"]) >= 1, "{map}");
        assert!(map["complete"].as_bool().unwrap_or(false), "{map}");
        assert!(number(&map["private"]["committed"]) >= 64 << 20, "{map}");
        assert!(number(&map["image"]) > 0, "{map}");
        // This thread's stack has its guard page.
        assert!(number(&map["stacks"]["allocations"]) >= 1, "{map}");
        let top = map["top"].as_array().cloned().unwrap_or_default();
        assert!(
            !top.is_empty() && top.len() <= imp::TOP_ALLOCATIONS,
            "{map}"
        );
        assert!(
            top.windows(2)
                .all(|pair| number(&pair[0]["committed"]) >= number(&pair[1]["committed"])),
            "{map}"
        );
        assert!(
            top.iter().any(|allocation| allocation["kind"] == "heap"
                && number(&allocation["committed"]) >= 64 << 20),
            "the block is the heap's: {map}"
        );
        assert!(
            number(&map["heaps"]["walk"]["entries"]) <= u64::from(imp::WALK_ENTRIES),
            "{map}"
        );
        drop(block);
    }
}
