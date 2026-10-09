import { isIosRuntime } from "./iosRuntime";

/** WKWebView focus scrolling must not move the fixed app behind the status bar. */
export function installIosKeyboardViewport(): void {
  if (!isIosRuntime()) return;
  const root = document.documentElement;
  const viewport = window.visualViewport;
  let frame = 0;
  const publish = () => {
    frame = 0;
    const height = viewport?.height ?? window.innerHeight;
    // iOS reduces innerHeight by the outer focus scroll; adding it back recovers the layout height.
    const layoutHeight = window.innerHeight + window.scrollY;
    const inset = Math.max(0, layoutHeight - height);
    root.style.setProperty("--hub-mobile-viewport-height", `${height}px`);
    root.style.setProperty("--hub-mobile-keyboard-inset", `${inset}px`);
    root.dataset.mobileKeyboard = inset > 80 ? "open" : "closed";
    if (window.scrollX !== 0 || window.scrollY !== 0) window.scrollTo(0, 0);
    window.dispatchEvent(new Event("hub:mobile-viewport"));
  };
  const schedule = () => {
    if (frame === 0) frame = requestAnimationFrame(publish);
  };
  publish();
  viewport?.addEventListener("resize", schedule);
  viewport?.addEventListener("scroll", schedule);
  window.addEventListener("resize", schedule);
  document.addEventListener("focusin", schedule);
}
