import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { requestAndroidNative } from "../shared/platform/androidNative";

/** Optional native feedback follows the system setting and never delays the feature action. */
export function mobileHaptic(kind: "longPress" | "send" | "toggle"): void {
  if (isAndroidRuntime()) void requestAndroidNative("haptics.perform", { kind }).catch(() => undefined);
}
