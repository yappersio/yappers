use hub_core::ids::RoomOperationId;
use redb::{Database, Durability, ReadableDatabase, TableDefinition};

const COLORS: TableDefinition<&[u8], u8> = TableDefinition::new("colors");
const STACK: TableDefinition<u64, &[u8]> = TableDefinition::new("stack");
const VISITING: u8 = 1;
const DONE: u8 = 2;
const ENTER: u8 = 1;
const EXIT: u8 = 2;

pub(crate) struct Counts {
    pub(crate) operation_count: u64,
    pub(crate) edge_count: u64,
}

pub(crate) enum Error<E> {
    Callback(E),
    Cycle,
    WorkLimit,
    Storage(redb::Error),
    CorruptScratch(&'static str),
}

fn storage<E>(error: impl Into<redb::Error>) -> Error<E> {
    Error::Storage(error.into())
}

/// Traverses the reachable ancestry of `roots`, calling `dependencies` on
/// first visit (ENTER) of each operation and `on_finish` once all of that
/// operation's dependencies have themselves finished (EXIT, i.e.
/// dependency-first / post-order). The summary-only caller passes a no-op
/// `on_finish`, leaving its counts and behavior unchanged; a caller that
/// needs the exact dependency-first operation order (bounded by
/// `work_limit`, like every other traversal effect) collects it there.
pub(crate) fn traverse<E>(
    database: &Database,
    roots: &[RoomOperationId],
    work_limit: u64,
    mut dependencies: impl FnMut(RoomOperationId) -> Result<Vec<RoomOperationId>, E>,
    mut on_finish: impl FnMut(RoomOperationId) -> Result<(), E>,
) -> Result<Counts, Error<E>> {
    let mut depth = 0_u64;
    push_roots(database, &mut depth, roots)?;
    let mut work = 0_u64;
    let mut operation_count = 0_u64;
    let mut edge_count = 0_u64;

    while depth != 0 {
        if work >= work_limit {
            return Err(Error::WorkLimit);
        }
        let task = pop(database, &mut depth)?;
        work = work.checked_add(1).ok_or(Error::WorkLimit)?;
        let color = color(database, task.operation_id)?;
        if task.kind == ENTER {
            match color {
                Some(DONE) => continue,
                Some(VISITING) => return Err(Error::Cycle),
                Some(_) => return Err(Error::CorruptScratch("invalid scratch color")),
                None => {}
            }
            let mut children = dependencies(task.operation_id).map_err(Error::Callback)?;
            children.sort_unstable();
            children.dedup();
            edge_count = edge_count
                .checked_add(u64::try_from(children.len()).map_err(|_| Error::WorkLimit)?)
                .ok_or(Error::WorkLimit)?;
            expand(database, &mut depth, task.operation_id, &children)?;
        } else if task.kind == EXIT {
            if color != Some(VISITING) {
                return Err(Error::CorruptScratch("invalid scratch exit"));
            }
            finish(database, task.operation_id)?;
            on_finish(task.operation_id).map_err(Error::Callback)?;
            operation_count = operation_count.checked_add(1).ok_or(Error::WorkLimit)?;
        } else {
            return Err(Error::CorruptScratch("invalid scratch task"));
        }
    }
    Ok(Counts {
        operation_count,
        edge_count,
    })
}

#[derive(Clone, Copy)]
struct Task {
    operation_id: RoomOperationId,
    kind: u8,
}

fn encode_task(task: Task) -> [u8; 33] {
    let mut bytes = [0; 33];
    bytes[..32].copy_from_slice(task.operation_id.as_bytes());
    bytes[32] = task.kind;
    bytes
}

fn decode_task(bytes: &[u8]) -> Result<Task, &'static str> {
    let bytes: [u8; 33] = bytes
        .try_into()
        .map_err(|_| "invalid scratch task length")?;
    Ok(Task {
        operation_id: RoomOperationId::from_bytes(bytes[..32].try_into().unwrap()),
        kind: bytes[32],
    })
}

fn push_roots<E>(
    database: &Database,
    depth: &mut u64,
    roots: &[RoomOperationId],
) -> Result<(), Error<E>> {
    let mut write = database.begin_write().map_err(storage)?;
    write.set_durability(Durability::None).map_err(storage)?;
    {
        let _colors = write.open_table(COLORS).map_err(storage)?;
        let mut stack = write.open_table(STACK).map_err(storage)?;
        for operation_id in roots.iter().rev().copied() {
            let bytes = encode_task(Task {
                operation_id,
                kind: ENTER,
            });
            stack.insert(&*depth, bytes.as_slice()).map_err(storage)?;
            *depth = depth.checked_add(1).ok_or(Error::WorkLimit)?;
        }
    }
    write.commit().map_err(storage)
}

fn pop<E>(database: &Database, depth: &mut u64) -> Result<Task, Error<E>> {
    *depth = depth.checked_sub(1).ok_or(Error::WorkLimit)?;
    let mut write = database.begin_write().map_err(storage)?;
    write.set_durability(Durability::None).map_err(storage)?;
    let bytes = {
        let mut stack = write.open_table(STACK).map_err(storage)?;
        stack
            .remove(&*depth)
            .map_err(storage)?
            .ok_or(Error::CorruptScratch("missing scratch task"))?
            .value()
            .to_vec()
    };
    write.commit().map_err(storage)?;
    decode_task(&bytes).map_err(Error::CorruptScratch)
}

fn color<E>(database: &Database, operation_id: RoomOperationId) -> Result<Option<u8>, Error<E>> {
    let read = database.begin_read().map_err(storage)?;
    let colors = read.open_table(COLORS).map_err(storage)?;
    let color = colors
        .get(operation_id.as_bytes().as_slice())
        .map(|value| value.map(|value| value.value()))
        .map_err(storage)?;
    Ok(color)
}

fn expand<E>(
    database: &Database,
    depth: &mut u64,
    operation_id: RoomOperationId,
    children: &[RoomOperationId],
) -> Result<(), Error<E>> {
    let needed = u64::try_from(children.len())
        .map_err(|_| Error::WorkLimit)?
        .checked_add(1)
        .ok_or(Error::WorkLimit)?;
    depth.checked_add(needed).ok_or(Error::WorkLimit)?;
    let mut write = database.begin_write().map_err(storage)?;
    write.set_durability(Durability::None).map_err(storage)?;
    {
        write
            .open_table(COLORS)
            .map_err(storage)?
            .insert(operation_id.as_bytes().as_slice(), &VISITING)
            .map_err(storage)?;
        let mut stack = write.open_table(STACK).map_err(storage)?;
        let exit = encode_task(Task {
            operation_id,
            kind: EXIT,
        });
        stack.insert(&*depth, exit.as_slice()).map_err(storage)?;
        *depth += 1;
        for child in children.iter().rev().copied() {
            let enter = encode_task(Task {
                operation_id: child,
                kind: ENTER,
            });
            stack.insert(&*depth, enter.as_slice()).map_err(storage)?;
            *depth += 1;
        }
    }
    write.commit().map_err(storage)
}

fn finish<E>(database: &Database, operation_id: RoomOperationId) -> Result<(), Error<E>> {
    let mut write = database.begin_write().map_err(storage)?;
    write.set_durability(Durability::None).map_err(storage)?;
    write
        .open_table(COLORS)
        .map_err(storage)?
        .insert(operation_id.as_bytes().as_slice(), &DONE)
        .map_err(storage)?;
    write.commit().map_err(storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_traversal_detects_a_synthetic_cycle() {
        let file = tempfile::tempfile().unwrap();
        let database = Database::builder()
            .set_cache_size(16 * 1024 * 1024)
            .create_file(file)
            .unwrap();
        let first = RoomOperationId::from_bytes([1; 32]);
        let second = RoomOperationId::from_bytes([2; 32]);
        let result = traverse(
            &database,
            &[first],
            16,
            |operation_id| {
                Ok::<_, core::convert::Infallible>(if operation_id == first {
                    vec![second]
                } else {
                    vec![first]
                })
            },
            |_operation_id| Ok(()),
        );
        assert!(matches!(result, Err(Error::Cycle)));
    }

    #[test]
    fn disk_traversal_counts_exits_and_done_skips_against_work_limit() {
        let first = RoomOperationId::from_bytes([1; 32]);
        let second = RoomOperationId::from_bytes([2; 32]);
        let root = RoomOperationId::from_bytes([3; 32]);
        for (work_limit, succeeds) in [(6, false), (7, true)] {
            let file = tempfile::tempfile().unwrap();
            let database = Database::builder()
                .set_cache_size(16 * 1024 * 1024)
                .create_file(file)
                .unwrap();
            let result = traverse(
                &database,
                &[root],
                work_limit,
                |operation_id| {
                    Ok::<_, core::convert::Infallible>(if operation_id == root {
                        vec![first, second]
                    } else if operation_id == second {
                        vec![first]
                    } else {
                        vec![]
                    })
                },
                |_operation_id| Ok(()),
            );
            if succeeds {
                match result {
                    Ok(counts) => {
                        assert_eq!(counts.operation_count, 3);
                        assert_eq!(counts.edge_count, 3);
                    }
                    Err(_) => panic!("seven tasks must complete the synthetic diamond"),
                }
            } else {
                assert!(matches!(result, Err(Error::WorkLimit)));
            }
        }
    }
}
