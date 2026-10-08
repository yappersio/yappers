/** A bounded native shim supplies WebView insets and system-bar appearance, with no plugin. */
import { installMobileFocusFollow } from "./focusViewport";
interface MobileWindow extends Window {
  HubMobile?: { insets(): string; bars(status: string, navigation: string, lightStatus: boolean, lightNavigation: boolean): void; landscape(active: boolean): void; language?(locale: string): void };
}

export function setMobileLandscape(active: boolean): void {
  (window as MobileWindow).HubMobile?.landscape?.(active);
}

export function installMobileNativeMetrics(): () => void {
  const stopFocus = installMobileFocusFollow();
  const native = (window as MobileWindow).HubMobile;
  const root = document.documentElement;
  let nativeHeight: number | null = null;
  function publish() {
    let fontChanged = false;
    try {
      const insets = native ? JSON.parse(native.insets()) as Record<string, number> : {};
      for (const side of ["top", "bottom", "left", "right"] as const) {
        const value = insets[side];
        if (Number.isFinite(value) && value >= 0 && value < 1000) root.style.setProperty(`--hub-mobile-safe-${side}`, `${value}px`);
      }
      if (Number.isFinite(insets.fontScale) && insets.fontScale! >= .5 && insets.fontScale! <= 3) {
        const scale = String(insets.fontScale);
        fontChanged = root.style.getPropertyValue("--hub-mobile-font-scale") !== scale;
        root.style.setProperty("--hub-mobile-font-scale", scale);
        root.dataset.mobileFont = insets.fontScale! >= 1.3 ? "large" : "normal";
      }
      if (Number.isFinite(insets.ime) && Number.isFinite(insets.screenHeight)) {
        const available = Math.max(0, insets.screenHeight! - insets.ime!);
        root.dataset.mobileKeyboard = insets.ime! > 0 ? "open" : "closed";
        nativeHeight = available;
        root.style.setProperty("--hub-mobile-native-viewport-height", `${available}px`);
      }
    } catch { /* Keep the existing env/fallback values until the native window has insets. */ }
    const available = Math.min(window.visualViewport?.height ?? window.innerHeight, nativeHeight ?? Infinity);
    const height = `${Math.max(0, available)}px`;
    if (root.style.getPropertyValue("--hub-mobile-viewport-height") !== height || fontChanged) {
      root.style.setProperty("--hub-mobile-viewport-height", height);
      window.dispatchEvent(new Event("hub:mobile-viewport"));
    }
  }
  function appearance() {
    const style = getComputedStyle(root);
    const pixel = root.classList.contains("hub-exp-pixel");
    const status = style.getPropertyValue("--mobile-header-surface").trim() || style.getPropertyValue(pixel ? "--pixel-roof-900" : "--hub-surface-chrome-solid").trim();
    const navigation = style.getPropertyValue("--mobile-navigation-surface").trim() || style.getPropertyValue("--hub-surface-nav-solid").trim();
    const light = root.dataset.hubScheme === "light";
    native?.bars(status, navigation, pixel ? false : light, light);
    native?.language?.(root.lang);
  }
  publish();
  appearance();
  window.addEventListener("hub:insets", publish);
  window.addEventListener("resize", publish);
  window.visualViewport?.addEventListener("resize", publish);
  window.visualViewport?.addEventListener("scroll", publish);
  const observer = new MutationObserver(appearance);
  observer.observe(root, { attributes: true, attributeFilter: ["class", "data-hub-scheme", "lang"] });
  return () => {
    stopFocus(); observer.disconnect(); window.removeEventListener("hub:insets", publish);
    window.removeEventListener("resize", publish);
    window.visualViewport?.removeEventListener("resize", publish);
    window.visualViewport?.removeEventListener("scroll", publish);
  };
}
