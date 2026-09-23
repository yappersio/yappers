import { StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";

import { I18nProvider } from "../i18n/I18nProvider";
import { preferredLocale } from "../i18n/locale";
import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import { App } from "./App";
import { SnapshotOwner } from "./bootstrap/SnapshotOwner";
import { DesktopContextMenuOwner } from "./DesktopContextMenuOwner";

let desktopRoot: Root | null = null;
let contextMenuOwner: {
  container: Document;
  listener: (event: MouseEvent) => void;
} | null = null;

export function mountDesktopApp(container: HTMLElement): void {
  if (desktopRoot !== null) {
    throw new Error("Desktop app is already mounted");
  }
  const locale = preferredLocale(navigator.languages ?? [navigator.language]);
  document.documentElement.lang = locale;
  const listener = (event: MouseEvent) => {
    event.preventDefault();
  };
  document.addEventListener("contextmenu", listener, { capture: true });
  contextMenuOwner = { container: document, listener };
  desktopRoot = createRoot(container);
  desktopRoot.render(
    <StrictMode>
      <I18nProvider locale={locale}>
        <HubMotionProvider>
          <SnapshotOwner>
            <App />
          </SnapshotOwner>
          <DesktopContextMenuOwner root={document} />
        </HubMotionProvider>
      </I18nProvider>
    </StrictMode>,
  );
}

export function unmountDesktopApp(): void {
  desktopRoot?.unmount();
  if (contextMenuOwner !== null) {
    contextMenuOwner.container.removeEventListener(
      "contextmenu",
      contextMenuOwner.listener,
      { capture: true },
    );
    contextMenuOwner = null;
  }
  desktopRoot = null;
}
