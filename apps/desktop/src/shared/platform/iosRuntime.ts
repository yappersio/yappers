/** The native marker also identifies iPads whose WebView sends a desktop user agent. */
export function isIosRuntime(userAgent: string = globalThis.navigator?.userAgent ?? ""): boolean {
  return /iPhone|iPad|iPod/iu.test(userAgent) ||
    (globalThis as typeof globalThis & { __YAPPERS_IOS__?: boolean }).__YAPPERS_IOS__ === true;
}
