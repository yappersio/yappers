// A small bounded memory for the watchers: what they have already looked at, per channel or per
// friend, without growing with every conversation the session ever saw.

/** Sets `key` to `value`, makes it the newest entry and drops the oldest ones past `max`. */
export function rememberBounded<Key, Value>(
  memory: Map<Key, Value>,
  key: Key,
  value: Value,
  max: number,
): void {
  memory.delete(key);
  memory.set(key, value);
  while (memory.size > max) {
    const oldest = memory.keys().next();
    if (oldest.done === true) return;
    memory.delete(oldest.value);
  }
}
