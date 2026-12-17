// A Yapp's own icon (the bundle's declared `icon` entry or root icon.png / icon.jpg), read by the
// host and shown as a data URL. Each icon is read once per session: the first ask starts one host
// call that every other ask for the same icon shares, and the answer (a picture, or none) is kept.
// A call that fails is not kept, so the next ask tries again (a bundle still downloading has no
// icon yet). Rows, cards and chips draw the generic mark until, and unless, this answers.

import { useEffect, useRef, useState } from "react";

import { webxdcIcon } from "../../bridge/webxdcBridge";
import { memoryScaledBudget } from "../../shared/browser/deviceMemory";
import { BoundedLruCache } from "../../shared/cache/boundedLruCache";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/**
 * Where an icon is read from: a Yapp held on this device (official or in My Yapps) by bundle
 * hash, or a Yapp message's instance with the icon hash its message claims. No claimed icon means
 * no host call at all.
 */
export type YappIconSource =
  | { kind: "held"; id: string }
  | { kind: "instance"; instance: string; iconHash: string | null };

export const YAPP_ICON_CACHE_MAX_ENTRIES = 128;
const YAPP_ICON_CACHE_BASE_BYTES = 4 * 1024 * 1024;

/** Only calls still in flight: settled answers move into the bounded cache below. */
const loads = new Map<string, Promise<string | null>>();
/** The answers already in, so a row drawn again shows its icon on its first paint. */
const settled = new BoundedLruCache<string | null>({
  maxEntries: YAPP_ICON_CACHE_MAX_ENTRIES,
  maxBytes: memoryScaledBudget(isMobileRuntime() ? YAPP_ICON_CACHE_BASE_BYTES / 2 : YAPP_ICON_CACHE_BASE_BYTES),
  sizeOf: (url) => (url === null ? 16 : url.length * 2 + 16),
});

/** What identifies the icon's bytes; equal keys are the same picture. */
export function yappIconKey(source: YappIconSource): string | null {
  if (source.kind === "held") return `held:${source.id}`;
  return source.iconHash === null ? null : `icon:${source.iconHash}`;
}

/** The icon as a data URL, or null when the Yapp has none or it could not be read. */
export function loadYappIcon(source: YappIconSource): Promise<string | null> {
  const key = yappIconKey(source);
  if (key === null) return Promise.resolve(null);
  const cached = settled.get(key);
  if (cached !== undefined) return Promise.resolve(cached);
  const pending = loads.get(key);
  if (pending !== undefined) return pending;
  let load: Promise<string | null>;
  load = webxdcIcon(source.kind === "held" ? source : { kind: "instance", instance: source.instance }).then(
    (icon) => {
      const url = icon === null ? null : `data:${icon.mime};base64,${icon.base64}`;
      settled.set(key, url);
      return url;
    },
    () => null,
  ).finally(() => {
    if (loads.get(key) === load) loads.delete(key);
  });
  loads.set(key, load);
  return load;
}

/** Forget every answer, for a test or an account change. */
export function resetYappIcons(): void {
  loads.clear();
  settled.clear();
}

/** The Yapp's icon as a data URL once it is read; null while it loads, when it has none, or for no source. */
export function useYappIcon(source: YappIconSource | null | undefined): string | null {
  const key = source ? yappIconKey(source) : null;
  const latest = useRef(source);
  latest.current = source;
  const [answer, setAnswer] = useState<{ key: string; url: string | null } | null>(null);
  useEffect(() => {
    const current = latest.current;
    if (key === null || !current) return undefined;
    let live = true;
    void loadYappIcon(current).then((url) => {
      if (live) setAnswer({ key, url });
    });
    return () => {
      live = false;
    };
  }, [key]);
  if (key === null) return null;
  if (answer !== null && answer.key === key) return answer.url;
  return settled.peek(key) ?? null;
}
