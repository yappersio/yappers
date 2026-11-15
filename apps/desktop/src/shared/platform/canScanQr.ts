import { isAndroidRuntime } from "./mobileRuntime";
import { isIosRuntime } from "./iosRuntime";

/**
 * Whether this build shows a camera scanner: exactly where `MobileQrScanButton` or
 * `IOSQrScanButton` render. A UI default only; the backend accepts either code kind.
 */
export function canScanQr(): boolean {
  return (isAndroidRuntime() && globalThis.window?.HubNative !== undefined) || isIosRuntime();
}
