import "./iosOnboardingScroll.css";

/** Keep onboarding cards within the iOS webview's visible stage. */
export function installIosOnboardingScroll(userAgent: string = globalThis.navigator?.userAgent ?? ""): void {
  if (!/iPhone|iPad|iPod/iu.test(userAgent)) return;
  document.documentElement.dataset.iosRuntime = "";
}
