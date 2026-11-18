import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { requestAndroidNative } from "../shared/platform/androidNative";
import { deviceStorage, MOBILE_HAPTICS_KEY } from "../shared/storage/scopedStorage";

function readPreference(fallback: boolean): boolean {
  try { return deviceStorage.getItem(MOBILE_HAPTICS_KEY) !== "false"; } catch { return fallback; }
}
let enabled = readPreference(true);
const listeners = new Set<() => void>();
function notify(): void { for (const listener of listeners) listener(); }
function onStorage(event: StorageEvent): void {
  if (event.key !== null && event.key !== MOBILE_HAPTICS_KEY) return;
  const next = readPreference(enabled);
  if (next !== enabled) { enabled = next; notify(); }
}

export function mobileHapticsEnabled(): boolean { return enabled; }
export function setMobileHapticsEnabled(next: boolean): void {
  enabled = next;
  try { deviceStorage.setItem(MOBILE_HAPTICS_KEY, String(next)); } catch { /* Keep this session's explicit choice. */ }
  notify();
}
export function subscribeMobileHaptics(listener: () => void): () => void {
  if (listeners.size === 0) window.addEventListener("storage", onStorage);
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("storage", onStorage);
  };
}

/** Optional native feedback follows the system setting and never delays the feature action. */
export function mobileHaptic(kind: "longPress" | "send" | "toggle" | "error"): void {
  if (isAndroidRuntime() && mobileHapticsEnabled()) void requestAndroidNative("haptics.perform", { kind }).catch(() => undefined);
}
