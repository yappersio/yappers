// Window chrome bridge (design-system 9.4 and 9.10, owner decisions D1 and
// D1b): the custom title strip's window controls and window menu, the
// maximise-state listener, and the hidden-until-painted reveal. Wraps
// `@tauri-apps/api/window` with only the permissions `capabilities/main.json`
// grants (minimise, toggle maximise, is maximised, close, and the resize
// event behind `core:event:allow-listen`). Close hides to the tray through
// the existing Rust close handler. The reveal and the window's background
// colour go through Hub's own commands: Rust shows the window once, only
// while the app runs, painted in the look's window colour, so neither a
// start nor a maximise shows a colour of another look. Every call is best
// effort: in the preview and in tests there is no native window, and a
// failed window call never becomes an app error.

import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

/**
 * Owner decision D1 is approved: the window has no native decorations and
 * the title strip draws its own controls and window menu. With `false`, the
 * native bar stays above the strip and neither is rendered.
 */
export const CUSTOM_WINDOW_CHROME = true;

/** The subset of the Tauri window the shell uses; tests pass a fake. */
export interface ChromeWindow {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  isMaximized(): Promise<boolean>;
  setSimpleFullscreen(fullscreen: boolean): Promise<void>;
  close(): Promise<void>;
  onResized(handler: () => void): Promise<() => void>;
}

/** Hub's window commands (`window_lifecycle.rs`); tests pass a fake. */
export type ChromeCommand = (
  command: "reveal_main_window" | "set_main_window_background",
  args: WindowColor,
) => Promise<void>;

/** An opaque colour, 0 to 255 per channel. */
export interface WindowColor {
  red: number;
  green: number;
  blue: number;
}

/** `#101114`, the colour `tauri.conf.json` creates the window with. */
export const DEFAULT_WINDOW_COLOR: WindowColor = { red: 16, green: 17, blue: 20 };

/** A computed `rgb()` or `rgba()` colour, or null when it is not opaque enough to paint (pure). */
export function parseComputedColor(value: string): WindowColor | null {
  const match = /^rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)(?:[\s,/]+([\d.]+%?))?\s*\)$/.exec(value.trim());
  if (match === null) return null;
  const alpha = match[4] === undefined ? 1 : match[4].endsWith("%") ? Number.parseFloat(match[4]) / 100 : Number(match[4]);
  if (!(alpha > 0.5)) return null;
  const channel = (text: string | undefined) => Math.min(255, Number(text));
  return { red: channel(match[1]), green: channel(match[2]), blue: channel(match[3]) };
}

/** The window colour the document paints (the root, else the body; design-system 2.4). */
export function documentWindowColor(doc: Document): WindowColor {
  const view = doc.defaultView;
  if (view === null) return DEFAULT_WINDOW_COLOR;
  return (
    parseComputedColor(view.getComputedStyle(doc.documentElement).backgroundColor) ??
    (doc.body === null ? null : parseComputedColor(view.getComputedStyle(doc.body).backgroundColor)) ??
    DEFAULT_WINDOW_COLOR
  );
}

function currentWindow(): ChromeWindow | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

let resolveWindow: () => ChromeWindow | null = currentWindow;
const nativeCommand: ChromeCommand = (command, args) => invoke(command, { ...args });
let runCommand: ChromeCommand = nativeCommand;

/** Tests only: swaps the window and the commands the bridge talks to. */
export function setChromeWindowForTest(
  next: (() => ChromeWindow | null) | null,
  command: ChromeCommand | null = null,
): void {
  resolveWindow = next ?? currentWindow;
  runCommand = command ?? nativeCommand;
}

async function run(action: (window: ChromeWindow) => Promise<void>): Promise<void> {
  const window = resolveWindow();
  if (window === null) return;
  try {
    await action(window);
  } catch {
    // No native window (preview, tests) or a refused call: nothing to recover.
  }
}

export function minimizeWindow(): Promise<void> {
  return run((window) => window.minimize());
}

export function toggleMaximizeWindow(): Promise<void> {
  return run((window) => window.toggleMaximize());
}

/** Hides the window to the tray (the Rust close handler prevents the exit). */
export function closeWindow(): Promise<void> {
  return run((window) => window.close());
}

async function command(name: Parameters<ChromeCommand>[0], color: WindowColor): Promise<void> {
  try {
    await runCommand(name, color);
  } catch {
    // No native window (preview, tests): nothing to recover.
  }
}

/** The reveal waits at most this long for the active experience's kits (design-system 2.6). */
export const REVEAL_KIT_BOUND_MS = 1_000;

/**
 * Resolves once `kits` has settled (loaded or failed) or `boundMs` has
 * passed, whichever comes first, so the first frame the user sees is the
 * chosen experience and a slow or failed kit never holds the window (the
 * default decor is only that fallback).
 */
export function kitsOrBound(kits: Promise<unknown>, boundMs: number): Promise<"kits" | "bound"> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve("bound"), boundMs);
    const settle = () => {
      clearTimeout(timer);
      resolve("kits");
    };
    kits.then(settle, settle);
  });
}

/**
 * Shows the window after the first committed frame (design-system 2.4 step
 * 5, D1b), painted in `color` first. Rust shows it once, and never while the
 * app shuts down or after the user hid it to the tray.
 */
export function revealWindow(color: WindowColor): Promise<void> {
  return command("reveal_main_window", color);
}

/** Paints the window and its webview in `color`, so resize and maximise gaps match the look. */
export function paintWindowBackground(color: WindowColor): Promise<void> {
  return command("set_main_window_background", color);
}

export async function isWindowMaximized(): Promise<boolean> {
  const window = resolveWindow();
  if (window === null) return false;
  try {
    return await window.isMaximized();
  } catch {
    return false;
  }
}

/**
 * Makes the whole window full screen, or ends it (a watched screen share's stage, `Escape` or a
 * double click leaves it). On macOS this is the full screen that stays in the window's own Space:
 * native full screen moves the window to a Space of its own, and while it moves the page is
 * hidden, which ends the call's media, the watched stream with it. Elsewhere it is the window's
 * plain full screen. Nothing where there is no native window (the preview, tests).
 */
export function setWindowFullscreen(fullscreen: boolean): Promise<void> {
  return run((window) => window.setSimpleFullscreen(fullscreen));
}

/**
 * Calls `listener` with the maximise state now and after every resize (the
 * only event a maximise or restore produces). Returns the unsubscription;
 * a result that arrives after it is dropped.
 */
export function subscribeWindowMaximized(listener: (maximized: boolean) => void): () => void {
  const window = resolveWindow();
  if (window === null) return () => undefined;
  let active = true;
  let generation = 0;
  let unlisten: (() => void) | null = null;
  const read = () => {
    generation += 1;
    const current = generation;
    void isWindowMaximized().then((maximized) => {
      if (active && current === generation) listener(maximized);
    });
  };
  read();
  window.onResized(read).then(
    (stop) => {
      if (active) unlisten = stop;
      else stop();
    },
    () => undefined,
  );
  return () => {
    active = false;
    unlisten?.();
  };
}
