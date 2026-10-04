/** Mobile WebViews use platform services instead of desktop window and input integrations. */
export function isMobileRuntime(userAgent: string = globalThis.navigator?.userAgent ?? ""): boolean {
  return /Android|iPhone|iPad|iPod/iu.test(userAgent);
}

/** Keeps fixed app roots inside the visible WebView while the software keyboard is open. */
export function installMobileViewportMetrics(): () => void {
  const viewport = globalThis.window?.visualViewport;
  if (!isMobileRuntime() || viewport === undefined || viewport === null) return () => undefined;
  const root = document.documentElement;
  let frame = 0;
  const publish = () => {
    frame = 0;
    root.style.setProperty("--hub-mobile-viewport-height", `${Math.round(viewport.height)}px`);
    const keyboard = Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop);
    root.style.setProperty("--hub-mobile-keyboard-inset", `${Math.round(keyboard)}px`);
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
