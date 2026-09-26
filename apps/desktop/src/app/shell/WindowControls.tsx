// Window controls (design-system 9.4, owner decision D1): minimise,
// maximise or restore, and close (which hides to the tray through the
// existing Rust close handler), 46 px wide with the system's own caption
// glyphs (Segoe Fluent Icons, else Segoe MDL2 Assets), which Windows hints
// crisp at every scale. They are not tab stops, as Windows caption buttons are
// not; Alt+Space opens Hub's window menu, the keyboard path to the same
// actions. Without custom chrome the native bar keeps these and nothing is
// rendered.

import { useEffect, useState } from "react";

import {
  CUSTOM_WINDOW_CHROME,
  closeWindow,
  minimizeWindow,
  subscribeWindowMaximized,
  toggleMaximizeWindow,
} from "../../bridge/windowChromeBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { WindowMenu } from "./WindowMenu";

/** The caption glyphs' code points in Segoe Fluent Icons and Segoe MDL2 Assets. */
const GLYPH = {
  minimize: "\uE921",
  maximize: "\uE922",
  restore: "\uE923",
  close: "\uE8BB",
} as const;

function Glyph({ of }: { of: keyof typeof GLYPH }) {
  return (
    <span data-scope="window-controls" data-part="glyph" aria-hidden="true">
      {GLYPH[of]}
    </span>
  );
}

/** The window's maximise state, following every resize. */
export function useWindowMaximized(): boolean {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => subscribeWindowMaximized(setMaximized), []);
  return maximized;
}

export function WindowControls() {
  const { messages } = useI18n();
  const maximized = useWindowMaximized();
  if (!CUSTOM_WINDOW_CHROME) return null;
  const text = messages.shell.window;
  return (
    <div data-scope="window-controls" data-part="root">
      <WindowMenu maximized={maximized} />
      <button
        type="button"
        tabIndex={-1}
        data-scope="window-controls"
        data-part="minimize"
        aria-label={text.minimize}
        onClick={() => void minimizeWindow()}
      >
        <Glyph of="minimize" />
      </button>
      <button
        type="button"
        tabIndex={-1}
        data-scope="window-controls"
        data-part="maximize"
        aria-label={maximized ? text.restore : text.maximize}
        onClick={() => void toggleMaximizeWindow()}
      >
        <Glyph of={maximized ? "restore" : "maximize"} />
      </button>
      <button
        type="button"
        tabIndex={-1}
        data-scope="window-controls"
        data-part="close"
        aria-label={text.close}
        onClick={() => void closeWindow()}
      >
        <Glyph of="close" />
      </button>
    </div>
  );
}
