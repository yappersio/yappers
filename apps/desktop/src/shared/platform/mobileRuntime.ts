import { isIosRuntime } from "./iosRuntime";

/** Mobile WebViews use platform services instead of desktop window and input integrations. */
export function isMobileRuntime(userAgent: string = globalThis.navigator?.userAgent ?? ""): boolean {
  return /Android/iu.test(userAgent) || isIosRuntime(userAgent);
}

/** Android has a native Keystore provider; unsupported mobile targets keep their gates. */
export function isAndroidRuntime(userAgent: string = globalThis.navigator?.userAgent ?? ""): boolean {
  return /Android/iu.test(userAgent);
}

/** Keeps fixed app roots inside the visible WebView while the software keyboard is open. */
export function installMobileViewportMetrics(): () => void {
  const viewport = globalThis.window?.visualViewport;
  if (!isMobileRuntime() || viewport === undefined || viewport === null) return () => undefined;
  const root = document.documentElement;
  let frame = 0;
  const publish = () => {
    frame = 0;
    const nativeHeight = Number.parseFloat(root.style.getPropertyValue("--hub-mobile-native-viewport-height"));
    root.style.setProperty("--hub-mobile-viewport-height", `${Math.round(Number.isFinite(nativeHeight) ? Math.min(viewport.height, nativeHeight) : viewport.height)}px`);
    const keyboard = Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop);
    root.style.setProperty("--hub-mobile-keyboard-inset", `${Math.round(keyboard)}px`);
    if (!Number.isFinite(nativeHeight)) root.dataset.mobileKeyboard = keyboard > 80 ? "open" : "closed";
    window.dispatchEvent(new Event("hub:mobile-viewport"));
  };
  const schedule = () => {
    if (frame === 0) frame = requestAnimationFrame(publish);
  };
  publish();
  viewport.addEventListener("resize", schedule);
  viewport.addEventListener("scroll", schedule);
  return () => {
    if (frame !== 0) cancelAnimationFrame(frame);
    viewport.removeEventListener("resize", schedule);
    viewport.removeEventListener("scroll", schedule);
    root.style.removeProperty("--hub-mobile-viewport-height");
    root.style.removeProperty("--hub-mobile-keyboard-inset");
  };
}
