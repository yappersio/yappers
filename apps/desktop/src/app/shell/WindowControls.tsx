// Window controls (design-system 9.4, owner decision D1): minimise,
// maximise or restore, and close (which hides to the tray through the
// existing Rust close handler), 46 px wide with Lucide's rounded glyphs (the
// concepts' caption marks: nothing native). They are tab stops at the end of
// the title strip, in their visual order; Alt+Space also opens Hub's window
// menu with the same actions. Without custom chrome the native bar keeps
// these and nothing is rendered.

import { Copy, Minus, Square } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useState, type ReactNode } from "react";

import {
  CUSTOM_WINDOW_CHROME,
  closeWindow,
  minimizeWindow,
  subscribeWindowMaximized,
  toggleMaximizeWindow,
} from "../../bridge/windowChromeBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { WindowMenu } from "./WindowMenu";

/** The caption glyphs: a restore shows two stacked squares. */
const GLYPH: Record<"minimize" | "maximize" | "restore" | "close", ReactNode> = {
  minimize: <Minus size={14} strokeWidth={1.5} />,
  maximize: <Square size={11} strokeWidth={1.5} />,
  restore: <Copy size={11} strokeWidth={1.5} />,
  close: <CloseIcon size={14} strokeWidth={1.5} />,
};

function Glyph({ of }: { of: keyof typeof GLYPH }) {
  return (
    <span data-scope="window-controls" data-part="glyph" aria-hidden="true"
      className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-glyph"
    >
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
  if (!CUSTOM_WINDOW_CHROME || isMobileRuntime()) return null;
  return <DesktopWindowControls />;
}

function DesktopWindowControls() {
  const { messages } = useI18n();
  const maximized = useWindowMaximized();
  const text = messages.shell.window;
  return (
    <div data-scope="window-controls" data-part="root"
      className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-root"
    >
      <WindowMenu maximized={maximized} />
      <button
        type="button"
        data-scope="window-controls"
        data-part="minimize"
        aria-label={text.minimize}
        onClick={() => void minimizeWindow()}
        className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-minimize"
      >
        <Glyph of="minimize" />
      </button>
      <button
        type="button"
        data-scope="window-controls"
        data-part="maximize"
        aria-label={maximized ? text.restore : text.maximize}
        onClick={() => void toggleMaximizeWindow()}
        className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-maximize"
      >
        <Glyph of={maximized ? "restore" : "maximize"} />
      </button>
      <button
        type="button"
        data-scope="window-controls"
        data-part="close"
        aria-label={text.close}
        onClick={() => void closeWindow()}
        className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-close"
      >
        <Glyph of="close" />
      </button>
    </div>
  );
}
