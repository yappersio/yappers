// Shows an entry of a shared image loader (`imageLoader.ts`) in a component: retains the entry at
// its version while the component shows it, and reads the loader's snapshot. A null `id` or
// `version` (no picture is known to exist) retains nothing and shows nothing, whatever an older
// version left in the entry.

import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";

import { IDLE_SNAPSHOT, type ImageLoader, type ImageSnapshot } from "./imageLoader";

const noUnsubscribe = () => undefined;

/** The snapshot of entry `id` at `version` in `loader`; `args` is what the loader needs to load it. */
export function useImage<Args>(
  loader: ImageLoader<Args>,
  id: string | null,
  version: string | null,
  args: Args,
): ImageSnapshot {
  // The latest args reach the effect without restarting it: a version says when to reload.
  const argsRef = useRef(args);
  argsRef.current = args;
  useEffect(() => {
    if (id === null || version === null) return undefined;
    return loader.retain(id, version, argsRef.current);
  }, [loader, id, version]);

  const subscribe = useCallback(
    (listener: () => void) => (id === null ? noUnsubscribe : loader.subscribe(id, listener)),
    [loader, id],
  );
  const read = useCallback(
    () => (id === null || version === null ? IDLE_SNAPSHOT : loader.snapshot(id)),
    [loader, id, version],
  );
  return useSyncExternalStore(subscribe, read, read);
}

/** The URL of entry `id` at `version`, or null while there is none to show. */
export function useImageUrl<Args>(
  loader: ImageLoader<Args>,
  id: string | null,
  version: string | null,
  args: Args,
): string | null {
  return useImage(loader, id, version, args).url;
}
