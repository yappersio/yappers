// One media element kept for one key (a watch's session, a capture stream): made the first time it
// is asked for, handed out again while the key stands, and released as soon as the key is gone, so
// a picture moved between hosts is never made twice and a finished one is never kept alive.

export interface KeptElement<K, E> {
  /** `key`'s element: the kept one, or a new one made in place of any other. */
  take(key: K): E;
  /** Releases the kept element unless it is `key`'s; `null` releases it whatever it is. */
  keepOnly(key: K | null): void;
}

export function createKeptElement<K, E>(
  make: (key: K) => E,
  release: (element: E) => void,
): KeptElement<K, E> {
  let kept: { key: K; element: E } | null = null;
  const keepOnly = (key: K | null) => {
    if (kept === null || (key !== null && kept.key === key)) return;
    release(kept.element);
    kept = null;
  };
  return {
    take(key) {
      if (kept !== null && kept.key === key) return kept.element;
      keepOnly(null);
      kept = { key, element: make(key) };
      return kept.element;
    },
    keepOnly,
  };
}
