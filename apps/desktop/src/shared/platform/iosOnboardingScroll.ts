import "./iosOnboardingScroll.css";

/** Keep onboarding cards within the iOS webview's visible stage. */
export function installIosOnboardingScroll(userAgent: string = globalThis.navigator?.userAgent ?? ""): void {
  if (!isIosRuntime(userAgent)) return;
  document.documentElement.dataset.iosRuntime = "";
}

export function isIosRuntime(userAgent: string = globalThis.navigator?.userAgent ?? ""): boolean {
  return /iPhone|iPad|iPod/iu.test(userAgent);
}
