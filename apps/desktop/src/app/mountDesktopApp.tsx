import { StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";

import { I18nProvider } from "../i18n/I18nProvider";
import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import { App } from "./App";
import { SnapshotOwner } from "./bootstrap/SnapshotOwner";

let desktopRoot: Root | null = null;

export function mountDesktopApp(container: HTMLElement): void {
  if (desktopRoot !== null) {
    throw new Error("Desktop app is already mounted");
  }
  desktopRoot = createRoot(container);
  desktopRoot.render(
    <StrictMode>
      <I18nProvider locale="en">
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
  desktopRoot = null;
}
