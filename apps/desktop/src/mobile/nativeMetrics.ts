/** A bounded native shim supplies WebView insets and system-bar appearance, with no plugin. */
import { layerStack } from "../shared/ui/overlay/layerStack";
import { isIosRuntime } from "../shared/platform/iosRuntime";
import { installMobileFocusFollow } from "./focusViewport";
interface MobileWindow extends Window {
  HubMobile?: { drawers?(left:boolean,right:boolean):void; drawerBand?():string; insets(): string; bars(status: string, navigation: string, lightStatus: boolean, lightNavigation: boolean): void; landscape(active: boolean): void; language?(locale: string): void };
}

let drawerEdges={left:false,right:false};
function syncDrawerGestures():void {
  const free=layerStack.top()===null&&document.documentElement.dataset.mobileKeyboard!=="open";
  (window as MobileWindow).HubMobile?.drawers?.(free&&drawerEdges.left,free&&drawerEdges.right);
}
/**
 * The screen edges whose swipe opens a drawer. Android keeps a band of each for the app; an edge
 * not named here is the system's Back along its whole height, so one swipe never means two things.
 */
export function setMobileDrawerEdges(left:boolean,right:boolean):void {drawerEdges={left,right};syncDrawerGestures();}
export function mobileDrawerOpeningPoint(x:number,y:number):boolean {
  const native=(window as MobileWindow).HubMobile;
  try {
    const band=native?.drawerBand?JSON.parse(native.drawerBand()) as Record<string,unknown>:null;
    if(band&&typeof band.api==="number"&&band.api>=29){
      return band.reserved===true&&typeof band.edge==="number"&&typeof band.top==="number"&&typeof band.bottom==="number"&&
        (band.left===true&&x<=band.edge||band.right===true&&x>=window.innerWidth-band.edge)&&y>=band.top&&y<=band.bottom;
    }
  }catch{return false;}
  return x<=24||x>=window.innerWidth-24;
}

type Paint = { rgb: number[]; alpha: number };
function paint(value: string): Paint | null {
  const hex = value.match(/^#([\da-f]{6})([\da-f]{2})?$/iu);
  if (hex) return { rgb: [0, 2, 4].map(i => parseInt(hex[1]!.slice(i, i + 2), 16)), alpha: hex[2] ? parseInt(hex[2], 16) / 255 : 1 };
  const rgb = value.match(/^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+))?\s*\)$/iu);
  if (!rgb) return null;
  const channels = [Number(rgb[1]), Number(rgb[2]), Number(rgb[3])], alpha = rgb[4] === undefined ? 1 : Number(rgb[4]);
  return channels.every(n => Number.isFinite(n) && n >= 0 && n <= 255) && Number.isFinite(alpha) && alpha >= 0 && alpha <= 1 ? { rgb: channels, alpha } : null;
}
function opaque(value: Paint, underneath: Paint): Paint {
  return { rgb: value.rgb.map((channel, index) => Math.round(channel * value.alpha + underneath.rgb[index]! * (1 - value.alpha))), alpha: 1 };
}
function hexPaint(value: Paint): string { return `#${value.rgb.map(n => Math.round(n).toString(16).padStart(2, "0")).join("")}`; }

export function setMobileLandscape(active: boolean): void {
  (window as MobileWindow).HubMobile?.landscape?.(active);
}

/**
 * The height the app occupies: the visual viewport, clamped by a native reading where one is
 * trustworthy. WKWebView's visual viewport is the one that follows the keyboard (the iOS helper
 * writes it); its native insets can keep a closed keyboard's height, which left the lock screen
 * half height (m47), so iOS never clamps by them.
 */
export function mobileViewportHeight(
  visualHeight: number,
  nativeHeight: number | null,
  ios: boolean,
): number {
  return Math.max(0, Math.min(visualHeight, ios ? Infinity : nativeHeight ?? Infinity));
}

/** Explicit names are the native bridge's token contract, including landscape side insets. */
const SAFE_INSET_TOKENS = {
  top: "--hub-mobile-safe-top", bottom: "--hub-mobile-safe-bottom",
  left: "--hub-mobile-safe-left", right: "--hub-mobile-safe-right",
} as const;

export function installMobileNativeMetrics(): () => void {
  const stopFocus = installMobileFocusFollow();
  const root = document.documentElement;
  const stopLayers=layerStack.subscribe(syncDrawerGestures);
  let nativeHeight: number | null = null;
  function publish() {
    const native = (window as MobileWindow).HubMobile;
    let fontChanged = false;
    try {
      const insets = native ? JSON.parse(native.insets()) as Record<string, number> : {};
      for (const side of ["top", "bottom", "left", "right"] as const) {
        const value = insets[side];
        if (Number.isFinite(value) && value >= 0 && value < 1000) root.style.setProperty(SAFE_INSET_TOKENS[side], `${value}px`);
      }
      if (Number.isFinite(insets.fontScale) && insets.fontScale! >= .5 && insets.fontScale! <= 3) {
        const scale = String(insets.fontScale);
        fontChanged = root.style.getPropertyValue("--hub-mobile-font-scale") !== scale;
        root.style.setProperty("--hub-mobile-font-scale", scale);
        root.dataset.mobileFont = insets.fontScale! >= 1.3 ? "large" : "normal";
      }
      if (!isIosRuntime() && Number.isFinite(insets.ime) && Number.isFinite(insets.screenHeight)) {
        const available = Math.max(0, insets.screenHeight! - insets.ime!);
        root.dataset.mobileKeyboard = insets.ime! > 0 ? "open" : "closed";
        nativeHeight = available;
        root.style.setProperty("--hub-mobile-native-viewport-height", `${available}px`);
      }
    } catch { /* Keep the existing env/fallback values until the native window has insets. */ }
    syncDrawerGestures();
    // iOS has one height writer (`iosKeyboardViewport`): it follows the visual viewport and owns
    // the keyboard inset. A second writer here made every keyboard frame publish twice.
    if (!isIosRuntime()) {
      const available = mobileViewportHeight(
        window.visualViewport?.height ?? window.innerHeight,
        nativeHeight,
        false,
      );
      const height = `${Math.max(0, available)}px`;
      if (root.style.getPropertyValue("--hub-mobile-viewport-height") !== height || fontChanged) {
        root.style.setProperty("--hub-mobile-viewport-height", height);
        window.dispatchEvent(new Event("hub:mobile-viewport"));
      }
    } else if (fontChanged) {
      // The composer's line cap follows the font scale; the height itself is the iOS helper's.
      window.dispatchEvent(new Event("hub:mobile-viewport"));
    }
  }
  function appearance() {
    const native = (window as MobileWindow).HubMobile;
    const style = getComputedStyle(root);
    const main = document.querySelector<HTMLElement>(".mobile-main");
    const header = document.querySelector<HTMLElement>(".mobile-header");
    const nav = document.querySelector<HTMLElement>(".mobile-navigation");
    const solid = paint(style.getPropertyValue("--mobile-header-surface").trim()) ?? paint(style.getPropertyValue("--hub-surface-chrome-solid").trim());
    const base = main ? paint(getComputedStyle(main).backgroundColor) ?? solid : solid;
    if (!base || base.alpha !== 1) return; // Wait for real theme chrome; never send an invalid/fabricated colour.
    // Before the shell (onboarding, the lock screen) the pre-product strip is the top chrome and
    // the look's window colour runs to the bottom edge.
    const strip = main ? null : document.querySelector<HTMLElement>('[data-part="window-strip"][data-pre-product]');
    const top = header ?? strip;
    const bottom = main ? paint(style.getPropertyValue("--mobile-navigation-surface").trim()) : paint(style.getPropertyValue("--hub-bg-window").trim());
    const status = opaque((top ? paint(getComputedStyle(top).backgroundColor) : null) ?? solid ?? base, base);
    const navigation = opaque((nav ? paint(getComputedStyle(nav).backgroundColor) : null) ?? bottom ?? base, base);
    const light = (value: Paint) => value.rgb[0]! * .2126 + value.rgb[1]! * .7152 + value.rgb[2]! * .0722 > 140;
    native?.bars(hexPaint(status), hexPaint(navigation), light(status), light(navigation));
    native?.language?.(root.lang);
  }
  publish();
  appearance();
  window.addEventListener("hub:insets", publish);
  window.addEventListener("hub:mobile-chrome-ready", appearance);
  window.addEventListener("resize", publish);
  window.visualViewport?.addEventListener("resize", publish);
  window.visualViewport?.addEventListener("scroll", publish);
  const observer = new MutationObserver(appearance);
  observer.observe(root, { attributes: true, attributeFilter: ["class", "data-hub-scheme", "lang"] });
  return () => {
    setMobileDrawerEdges(false,false);stopLayers();stopFocus(); observer.disconnect(); window.removeEventListener("hub:insets", publish);window.removeEventListener("hub:mobile-chrome-ready", appearance);
    window.removeEventListener("resize", publish);
    window.visualViewport?.removeEventListener("resize", publish);
    window.visualViewport?.removeEventListener("scroll", publish);
  };
}
