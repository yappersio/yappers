// Opening and closing the panic prompt (test round 1, T44). A press of the panic shortcut brings the
// window back (it may sit in the tray, or minimized) and opens the prompt, whatever the app shows:
// the prompt renders in the lock layer, above the app and above its lock screen alike. When the prompt
// ends without a wipe -- cancelled, or the trigger turned off meanwhile -- a window that sat hidden
// goes back to the tray, so a stray press never leaves Hub open on the desktop.
//
// A second press while the window is coming back, or while the prompt is up, does nothing. Everything
// it touches comes in through `PanicOpenerDeps`, so the tests run it on fakes.

import type { PanicStore } from "./panicStore";

export interface PanicOpenerDeps {
  store: PanicStore;
  /** The panic trigger is on: a press may open the prompt. */
  armed(): boolean;
  /** Brings the window to the front; resolves whether it sat hidden before. */
  summon(): Promise<boolean>;
  /** Sends the window back to the tray. */
  hide(): Promise<void>;
}

export interface PanicOpener {
  /** A press of the shortcut. */
  request(): Promise<void>;
  /** The prompt ends without a wipe. */
  close(): void;
}

export function createPanicOpener(deps: PanicOpenerDeps): PanicOpener {
  let opening = false;
  let backToTray = false;

  return {
    async request() {
      if (opening || deps.store.getState().open || !deps.armed()) return;
      opening = true;
      let hidden: boolean;
      try {
        hidden = await deps.summon();
      } finally {
        opening = false;
      }
      // Turned off while the window was coming back: nothing to ask, and the window goes back.
      if (!deps.armed()) {
        if (hidden) void deps.hide();
        return;
      }
      backToTray = hidden;
      deps.store.getState().show();
    },

    close() {
      if (!deps.store.getState().open) return;
      deps.store.getState().hide();
      if (backToTray) {
        backToTray = false;
        void deps.hide();
      }
    },
  };
}
