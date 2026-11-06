// Structural sharing for data read from the backend: a fresh read that equals the
// previous one in some subtree keeps the previous subtree's identity, so selectors
// and memoised components that read only that subtree see nothing change.

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== "object") return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function shareArray(previous: readonly unknown[], next: readonly unknown[]): readonly unknown[] {
  // Allocated only once an item differs; until then the previous items are the result.
  let shared: unknown[] | null = null;
  for (let index = 0; index < next.length; index += 1) {
    const kept = shareStructure(previous[index], next[index]);
    if (shared === null && (index >= previous.length || !Object.is(kept, previous[index]))) {
      shared = previous.slice(0, index);
    }
    shared?.push(kept);
  }
  if (shared !== null) return shared;
  return previous.length === next.length ? previous : previous.slice(0, next.length);
}

function shareObject(
  previous: Record<string, unknown>,
  next: Record<string, unknown>,
): Record<string, unknown> {
  const keys = Object.keys(next);
  let same = keys.length === Object.keys(previous).length;
  const shared: Record<string, unknown> = {};
  for (const key of keys) {
    const kept = shareStructure(previous[key], next[key]);
    if (!(key in previous) || !Object.is(kept, previous[key])) same = false;
    shared[key] = kept;
  }
  return same ? previous : shared;
}

/**
 * `next`, with every array and plain-object subtree that deep-equals the same place in
 * `previous` replaced by `previous`'s; `previous` itself when the whole value is equal.
 * Other objects (maps, class instances) are compared by identity.
 */
export function shareStructure<T>(previous: unknown, next: T): T {
  if (Object.is(previous, next)) return previous as T;
  if (Array.isArray(previous) && Array.isArray(next)) return shareArray(previous, next) as T;
  if (isPlainObject(previous) && isPlainObject(next)) return shareObject(previous, next) as T;
  return next;
}
