/** Shared pending work, retained successes and retryable failures; no DOM or UI policy. */
export function createResourceLoader<Key, Value>(load: (key: Key) => Promise<Value>) {
  const pending = new Map<Key, Promise<Value>>();
  const ready = new Set<Key>();
  function ensure(key: Key): Promise<Value> {
    const existing = pending.get(key);
    if (existing !== undefined) return existing;
    const promise = Promise.resolve().then(() => load(key));
    pending.set(key, promise);
    void promise.then(() => {
      if (pending.get(key) === promise) ready.add(key);
    }, () => {
      if (pending.get(key) === promise) pending.delete(key);
    });
    return promise;
  }
  return { ensure, isReady: (key: Key) => ready.has(key) };
}
