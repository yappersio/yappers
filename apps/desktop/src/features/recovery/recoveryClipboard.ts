// The recovery words on the clipboard (test round 1, J): Copy puts the phrase there and takes it
// off again after a minute -- but only if the clipboard still holds it, so something the person
// copied since is never wiped.
//
// A webview reads and writes the clipboard only while its window is in front, so a clear that finds
// the window away tries once more when it comes back (for `FOCUS_GRACE_MS`), and then lets go: the
// phrase is kept here, in memory, only while a clear waits for it, never stored, and it stays here
// after the screen that copied it is gone (leaving the backup step must not leave the words on the
// clipboard). A copy made with the keyboard from the selected words is watched the same way
// (`watch`). Clipboard history tools outside the app may keep a copy; the screen says so.

/** How long a copied phrase may stay on the clipboard. */
export const CLIPBOARD_CLEAR_MS = 60_000;
/** How long a clear that could not run waits for the window to come back to the front. */
export const FOCUS_GRACE_MS = 10 * 60_000;

/** The part of the async clipboard this needs (`navigator.clipboard`). */
export interface ClipboardLike {
  writeText(text: string): Promise<void>;
  readText(): Promise<string>;
}

export interface RecoveryClipboardOptions {
  /** The clipboard, if the page may use one (`navigator.clipboard`, which insecure pages lack). */
  clipboard?: () => ClipboardLike | undefined;
  /** Calls `callback` when the window is next in front; returns a way to stop waiting. */
  whenFocused?: (callback: () => void) => () => void;
  clearAfterMs?: number;
  focusGraceMs?: number;
}

export type CopyOutcome = "copied" | "failed";

export interface RecoveryClipboard {
  /** Puts `phrase` on the clipboard and arms its clear; a new copy replaces the last one's wait. */
  copy(phrase: string): Promise<CopyOutcome>;
  /** Arms the clear for a phrase the person just copied by other means (the selected words). */
  watch(phrase: string): void;
  /** A phrase is on the clipboard and its clear has not finished yet. */
  waiting(): boolean;
}

/** Words separated by single blanks, so the same phrase reads the same wherever it was copied. */
function normalized(text: string): string {
  return text.trim().split(/\s+/u).join(" ");
}

function defaultClipboard(): ClipboardLike | undefined {
  return typeof navigator === "undefined" ? undefined : navigator.clipboard;
}

function windowFocus(callback: () => void): () => void {
  if (typeof window === "undefined") return () => undefined;
  window.addEventListener("focus", callback, { once: true });
  return () => window.removeEventListener("focus", callback);
}

export function createRecoveryClipboard(options: RecoveryClipboardOptions = {}): RecoveryClipboard {
  const clipboardOf = options.clipboard ?? defaultClipboard;
  const whenFocused = options.whenFocused ?? windowFocus;
  const clearAfterMs = options.clearAfterMs ?? CLIPBOARD_CLEAR_MS;
  const focusGraceMs = options.focusGraceMs ?? FOCUS_GRACE_MS;

  /**
   * Grows with every copy and every armed clear; a clear that finds it changed is out of date and
   * leaves the clipboard alone.
   */
  let counter = 0;
  /** What ends the wait of the newest phrase: its timer, or its wait for the window. */
  let cancel: (() => void) | null = null;
  /** The phrase that wait is for. */
  let armed: string | null = null;

  function stopWaiting(): void {
    cancel?.();
    cancel = null;
    armed = null;
  }

  /** Clears the clipboard if it holds `phrase`; `retry` when the clipboard cannot be used now. */
  async function clear(id: number, phrase: string): Promise<"finished" | "retry"> {
    const clipboard = clipboardOf();
    if (clipboard === undefined) return "finished";
    let held: string;
    try {
      held = await clipboard.readText();
    } catch {
      return "retry";
    }
    // Something newer was copied while the clipboard was read, or by someone else since.
    if (id !== counter || normalized(held) !== normalized(phrase)) return "finished";
    try {
      await clipboard.writeText("");
    } catch {
      return "retry";
    }
    return "finished";
  }

  async function run(id: number, phrase: string, mayWait: boolean): Promise<void> {
    const outcome = await clear(id, phrase);
    if (id !== counter) return;
    if (outcome === "finished" || !mayWait) {
      cancel = null;
      armed = null;
      return;
    }
    // The window is away: try once more when it comes back, and give up after a while.
    const stopFocus = whenFocused(() => {
      if (id !== counter) return;
      stopWaiting();
      void run(id, phrase, false);
    });
    const grace = setTimeout(() => {
      if (id !== counter) return;
      stopFocus();
      cancel = null;
      armed = null;
    }, focusGraceMs);
    cancel = () => {
      stopFocus();
      clearTimeout(grace);
    };
  }

  function arm(phrase: string): void {
    stopWaiting();
    counter += 1;
    const id = counter;
    const timer = setTimeout(() => void run(id, phrase, true), clearAfterMs);
    cancel = () => clearTimeout(timer);
    armed = phrase;
  }

  return {
    async copy(phrase) {
      const clipboard = clipboardOf();
      if (clipboard === undefined) return "failed";
      const before = armed;
      counter += 1;
      const request = counter;
      try {
        await clipboard.writeText(phrase);
      } catch {
        // The clipboard was not changed: what an earlier copy left there still gets its clear.
        if (request === counter && before !== null) arm(before);
        return "failed";
      }
      // A copy that began after this one arms its own clear, and that one covers the clipboard.
      if (request === counter) arm(phrase);
      return "copied";
    },
    watch(phrase) {
      if (normalized(phrase) !== "") arm(phrase);
    },
    waiting() {
      return cancel !== null;
    },
  };
}

/** The app's one recovery clipboard: its clear outlives the screen that copied. */
export const recoveryClipboard: RecoveryClipboard = createRecoveryClipboard();
