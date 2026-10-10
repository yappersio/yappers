import "./iosOnboardingScroll.css";
import { isIosRuntime } from "./iosRuntime";
export { isIosRuntime } from "./iosRuntime";

/** Keep onboarding cards within the iOS webview's visible stage. */
export function installIosOnboardingScroll(userAgent: string = globalThis.navigator?.userAgent ?? ""): void {
  if (!isIosRuntime(userAgent)) return;
  document.documentElement.dataset.iosRuntime = "";
}
