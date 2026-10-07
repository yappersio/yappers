// Whether the reader is looking at the window (plan slice T5): the window has the system's focus
// and its page is visible. Only then is a notification for the conversation on screen redundant,
// and only then does a message that arrives in the open conversation count as read (Discord-like:
// a minimised window, one in the background or another app in front leaves it unread).
//
// The focus is the newest focus signal of two sources, the page's own focus and blur events and
// the native window's (`bridge/windowFocusBridge.ts`); the native one follows a minimise or a click
// on another app even where WebView2 keeps the page visible and focused. The page must also report
// itself visible (hidden to the tray, where the platform says so) and focused. The state follows
// events, never a timer, so a window in the background reads it as fresh as one in front.

import { followWindowFocus } from "../../bridge/windowFocusBridge";

/** Where the attention is read from; tests pass fakes. */
export interface AttentionSources {
  /** The page reports itself visible. */
  visible(): boolean;
  /** The page reports itself focused. */
  hasFocus(): boolean;
  /** Calls `changed` each time the page's visibility changes. */
  followVisibility(changed: () => void): void;
  /** Calls `changed` with every focus signal, the page's and the native window's. */
  followFocus(changed: (focused: boolean) => void): void;
}

export interface WindowAttention {
  /** Whether the reader is looking at the window now. */
  attended(): boolean;
  /** Calls `listener` each time the reader comes back to the window; returns the removal. */
  onAttended(listener: () => void): () => void;
}

/** The attention over `sources`, which it starts following on first use. */
export function createWindowAttention(sources: AttentionSources): WindowAttention {
  const listeners = new Set<() => void>();
  let started = false;
  let focused = false;
  let last = false;

  const read = () => focused && sources.visible() && sources.hasFocus();

  function changed() {
    const now = read();
    const regained = now && !last;
    last = now;
    if (regained) for (const listener of [...listeners]) listener();
  }

  function start() {
    if (started) return;
    started = true;
    focused = sources.hasFocus();
    last = read();
    sources.followVisibility(changed);
    sources.followFocus((signal) => {
      focused = signal;
      changed();
    });
  }

  return {
    attended() {
      start();
      return read();
    },
    onAttended(listener) {
      start();
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

/** The app's window attention, for its lifetime. */
export const windowAttention = createWindowAttention({
  visible: () => document.visibilityState === "visible",
  hasFocus: () => document.hasFocus(),
  followVisibility(changed) {
    document.addEventListener("visibilitychange", changed);
  },
  followFocus(changed) {
    window.addEventListener("focus", () => changed(true));
    window.addEventListener("blur", () => changed(false));
    followWindowFocus(changed);
  },
});
