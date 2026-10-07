/** A bounded native shim supplies WebView insets and system-bar appearance, with no plugin. */
interface MobileWindow extends Window {
  HubMobile?: { insets(): string; bars(color: string, light: boolean): void; landscape(active: boolean): void };
}

export function setMobileLandscape(active: boolean): void {
  (window as MobileWindow).HubMobile?.landscape?.(active);
}

export function installMobileNativeMetrics(): () => void {
  const native = (window as MobileWindow).HubMobile;
  if (!native) return () => undefined;
  const root = document.documentElement;
  function publish() {
    try {
      const insets = JSON.parse(native!.insets()) as Record<string, number>;
      for (const side of ["top", "bottom", "left", "right"] as const) {
        const value = insets[side];
        if (Number.isFinite(value) && value >= 0 && value < 1000) root.style.setProperty(`--hub-mobile-safe-${side}`, `${value}px`);
      }
      if (Number.isFinite(insets.ime) && Number.isFinite(insets.screenHeight)) {
        const available = Math.max(0, insets.screenHeight! - insets.ime!);
        root.dataset.mobileKeyboard = insets.ime! > 0 ? "open" : "closed";
        root.style.setProperty("--hub-mobile-native-viewport-height", `${available}px`);
        root.style.setProperty("--hub-mobile-viewport-height", `${Math.min(window.visualViewport?.height ?? window.innerHeight, available)}px`);
      }
    } catch { /* Keep the existing env/fallback values until the native window has insets. */ }
  }
  function appearance() {
    native!.bars(getComputedStyle(root).getPropertyValue("--hub-surface-reading-solid").trim(), root.dataset.hubScheme === "light");
  }
  publish();
  appearance();
  window.addEventListener("hub:insets", publish);
  const observer = new MutationObserver(appearance);
  observer.observe(root, { attributes: true, attributeFilter: ["class", "data-hub-scheme"] });
  return () => { observer.disconnect(); window.removeEventListener("hub:insets", publish); };
}
