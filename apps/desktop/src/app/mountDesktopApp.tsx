import { StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";

import { I18nProvider } from "../i18n/I18nProvider";
import { resolveLocale } from "../i18n/locale";
import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import { targetUsesNativeContextMenu } from "../shared/ui/primitive/HubMenu";
import { App } from "./App";
import { SnapshotOwner } from "./bootstrap/SnapshotOwner";

let desktopRoot: Root | null = null;
let contextMenuOwner: {
  container: HTMLElement;
  listener: (event: MouseEvent) => void;
} | null = null;

export function mountDesktopApp(container: HTMLElement): void {
  if (desktopRoot !== null) {
    throw new Error("Desktop app is already mounted");
  }
  const locale = resolveLocale(document.documentElement.lang);
  document.documentElement.lang = locale;
  const listener = (event: MouseEvent) => {
    if (
      event.target instanceof Node &&
      container.contains(event.target) &&
      !targetUsesNativeContextMenu(event.target)
    ) {
      event.preventDefault();
    }
  };
  container.addEventListener("contextmenu", listener);
  contextMenuOwner = { container, listener };
  desktopRoot = createRoot(container);
  desktopRoot.render(
    <StrictMode>
      <I18nProvider locale={locale}>
        <HubMotionProvider>
          <SnapshotOwner>
            <App />
          </SnapshotOwner>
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
    );
    contextMenuOwner = null;
  }
  desktopRoot = null;
}
