import { StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { profilePreview } from "../dev/PreviewProfiler";

import { loadCatalog, loadedCatalog } from "../i18n/catalogs/loadCatalog";
import { I18nProvider } from "../i18n/I18nProvider";
import { readLocalePreference, resolveLocalePreference } from "../i18n/localePreference";
import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import { installBrowserGuard } from "../shared/ui/overlay/browserGuard";
import { LayerProvider } from "../shared/ui/overlay/LayerProvider";
import { TruncationTooltipHost } from "../shared/ui/overlay/TruncationTooltipHost";
import { createLayerRoots } from "../shared/ui/overlay/useLayerRoot";
import { App } from "./App";
import { beginAccountBoot } from "./bootstrap/accountBoot";
import { SnapshotOwner } from "./bootstrap/SnapshotOwner";
import { DesktopContextMenuOwner } from "./DesktopContextMenuOwner";
import { AccountsSwitchingHost } from "../features/accounts/AccountsSwitchingHost";

let desktopRoot: Root | null = null;
/** Undoes everything the mount installed on the window and document. */
let uninstall: (() => void) | null = null;

export function mountDesktopApp(container: HTMLElement): void {
  if (desktopRoot !== null) {
    throw new Error("Desktop app is already mounted");
  }
  // The page's first host calls, before any window is drawn: pending page-storage purges,
  // then the account bind.
  void beginAccountBoot();
  // The browser-surface guard comes before every other listener (design-system 6.2).
  const removeGuard = installBrowserGuard(window, { production: import.meta.env.PROD });
  // The layer roots exist before the first render (design-system 7.1).
  const roots = createLayerRoots(document);
  const preference = readLocalePreference();
  const systemLanguages = navigator.languages ?? [navigator.language];
  const locale = resolveLocalePreference(preference, systemLanguages);
  document.documentElement.lang = locale;
  // The native context menu is suppressed app-wide; Hub's own menus replace it.
  const suppressNativeMenu = (event: MouseEvent) => {
    event.preventDefault();
  };
  document.addEventListener("contextmenu", suppressNativeMenu, { capture: true });
  uninstall = () => {
    document.removeEventListener("contextmenu", suppressNativeMenu, { capture: true });
    removeGuard();
  };
  const root = createRoot(container);
  desktopRoot = root;
  const render = () => {
    if (desktopRoot !== root) return;
    root.render(profilePreview("desktop",
      <StrictMode>
        <I18nProvider initialPreference={preference} systemLanguages={systemLanguages}>
          <HubMotionProvider>
            <LayerProvider roots={roots}>
              <SnapshotOwner>
                <App />
              </SnapshotOwner>
              <AccountsSwitchingHost />
              <DesktopContextMenuOwner root={document} />
              <TruncationTooltipHost />
            </LayerProvider>
          </HubMotionProvider>
        </I18nProvider>
      </StrictMode>,
    ));
  };
  // A non-English device fetches its catalog first (a few ms from the app's own files); English is
  // always at hand. A failed fetch still renders, in English.
  if (loadedCatalog(locale) !== null) render();
  else void loadCatalog(locale).then(render, render);
}

export function unmountDesktopApp(): void {
  desktopRoot?.unmount();
  uninstall?.();
  uninstall = null;
  desktopRoot = null;
}
