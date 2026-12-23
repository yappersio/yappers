// The cascade layer order comes first. The app's modules import stylesheets of their own
// (GameIcon, the icon picker), which reach the browser before `styles/index.css`; the first
// layer statement the browser reads fixes the order of every layer, so it must be this one.
import "./styles/layers.css";
// macOS WKWebView has no requestIdleCallback: idle work gets the rest of each drawn frame there,
// never the whole frame (0.0.1 test #54). Installed before any module schedules idle work.
import "./shared/browser/idleCallbackInstall";
import { mountDesktopApp } from "./app/mountDesktopApp";
import { installVoiceDeviceChangeWake } from "./bridge/scopedVoiceBridge";
import { loadScopedVoiceKeyLayout } from "./features/scopedSpaces/scopedVoiceKeyBinding";
import { installMobileViewportMetrics, installTouchFocus, isAndroidRuntime, isMobileRuntime } from "./shared/platform/mobileRuntime";
import "./styles/index.css";
import "./styles/features/poke.css";
import "./mobile/MobileSurfaces.css";
import "./mobile/MobileFeel.css";
import "./mobile/MobileOverlays.css";
import "./mobile/MobileReading.css";
import { installMobileNativeMetrics } from "./mobile/nativeMetrics";
import { installMobileKitEffects } from "./mobile/mobileKitEffects";
import { installIosOnboardingScroll, isIosRuntime } from "./shared/platform/iosOnboardingScroll";
import { installIosKeyboardViewport } from "./shared/platform/iosKeyboardViewport";

// Push-to-talk caps name keys by this keyboard's layout; the map is ready long before a cap shows.
void loadScopedVoiceKeyLayout();

if (isMobileRuntime()) {
  document.documentElement.dataset.mobileRuntime = "";
  // Android draws edge-to-edge and often reports a 0 px CSS safe-area inset; the shell's
  // Android-only bottom floor covers that when the native bridge has no reading.
  document.documentElement.dataset.mobileOs = isAndroidRuntime() ? "android" : isIosRuntime() ? "ios" : "other";
  installIosOnboardingScroll();
  if (isIosRuntime()) installIosKeyboardViewport();
  else installMobileViewportMetrics();
  installMobileNativeMetrics();
  installTouchFocus();
  installMobileKitEffects();
}

if (import.meta.env.VITE_HUB_PREVIEW === "1") {
  // Explicit preview mode installs the mock backend before mount, including
  // production-React memory builds. Normal release builds drop this branch.
  // A `gallery-*` scenario mounts a gallery page of its own and returns
  // `false`, so the desktop app never mounts alongside it.
  void import("./dev/previewBackend").then(({ installPreview }) => {
    const root = document.getElementById("root")!;
    if (installPreview(root)) {
      mountDesktopApp(root);
    }
  });
} else {
  installVoiceDeviceChangeWake();
  mountDesktopApp(document.getElementById("root")!);
}
