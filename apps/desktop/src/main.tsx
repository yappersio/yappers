// The cascade layer order comes first. The app's modules import stylesheets of their own
// (GameIcon, the icon picker), which reach the browser before `styles/index.css`; the first
// layer statement the browser reads fixes the order of every layer, so it must be this one.
import "./styles/layers.css";
// macOS WKWebView has no requestIdleCallback; the polyfill adds it before the app mounts.
// The script path skips the package's looser typings, so lib.dom's IdleDeadline types stay.
import "requestidlecallback-polyfill/index.js";
import { mountDesktopApp } from "./app/mountDesktopApp";
import { installMobileViewportMetrics, isMobileRuntime } from "./shared/platform/mobileRuntime";
import "./styles/index.css";
import "./mobile/MobileSurfaces.css";
import "./mobile/MobileFeel.css";
import "./mobile/MobileOverlays.css";
import "./mobile/MobileReading.css";
import { installMobileNativeMetrics } from "./mobile/nativeMetrics";
import { installIosOnboardingScroll } from "./shared/platform/iosOnboardingScroll";

if (isMobileRuntime()) {
  document.documentElement.dataset.mobileRuntime = "";
  installMobileViewportMetrics();
  installMobileNativeMetrics();
  installIosOnboardingScroll();
}

if (import.meta.env.DEV && import.meta.env.VITE_HUB_PREVIEW === "1") {
  // Dev-only preview harness (`npm run dev:preview`): a mocked backend is
  // installed before the app mounts. Production builds drop this branch.
  // A `gallery-*` scenario mounts a gallery page of its own and returns
  // `false`, so the desktop app never mounts alongside it.
  void import("./dev/previewBackend").then(({ installPreview }) => {
    const root = document.getElementById("root")!;
    if (installPreview(root)) {
      mountDesktopApp(root);
    }
  });
} else {
  mountDesktopApp(document.getElementById("root")!);
}
