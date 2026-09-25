// The browser-surface guard (design-system 6.2). WebView2 enables browser
// accelerator keys by default, so `mountDesktopApp` installs this before any
// other listener: a capture-phase `keydown` guard on the window that only
// calls `preventDefault()` (never `stopPropagation()`, so Hub's shortcut
// registry still sees the key), and a non-passive `wheel` listener that
// prevents every Ctrl+wheel (touchpad pinch arrives as Ctrl plus wheel), so
// the view never zooms. Alt+Space goes to Hub's window menu while one is
// registered (custom window chrome, D1; design-system 9.4).

/** The fields of a key event the guard decides on. */
export interface GuardKey {
  key: string;
  code: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  isComposing?: boolean;
  keyCode?: number;
}

export interface BrowserGuardOptions {
  /** Production builds also block reload and DevTools keys; development and preview keep them. */
  production: boolean;
}

/** What the guard does with one key: nothing, prevent the browser's default, or open the window menu. */
export type GuardDecision = "pass" | "prevent" | "window-menu";

type Modifiers = "none" | "ctrl" | "ctrl-shift" | "shift" | "alt" | "any";

interface Rule {
  keys: readonly string[];
  codes?: readonly string[];
  modifiers: Modifiers;
  production?: true;
}

/** Letters match the produced key (the layout's letter), case-insensitively. */
const RULES: readonly Rule[] = [
  // find, print, command menu, save, open, view source, downloads, history, find next / previous
  { keys: ["f", "p", "s", "o", "u", "j", "h", "g"], modifiers: "ctrl" },
  { keys: ["p", "g"], modifiers: "ctrl-shift" },
  { keys: ["F3"], modifiers: "none" },
  { keys: ["F3"], modifiers: "shift" },
  // caret browsing
  { keys: ["F7"], modifiers: "any" },
  // zoom: both "=" keys and the numpad, minus, reset
  { keys: ["=", "+"], codes: ["Equal", "NumpadAdd"], modifiers: "ctrl" },
  { keys: ["=", "+"], codes: ["Equal", "NumpadAdd"], modifiers: "ctrl-shift" },
  { keys: ["-", "_"], codes: ["Minus", "NumpadSubtract"], modifiers: "ctrl" },
  { keys: ["-", "_"], codes: ["Minus", "NumpadSubtract"], modifiers: "ctrl-shift" },
  { keys: ["0"], codes: ["Digit0", "Numpad0"], modifiers: "ctrl" },
  // history navigation
  { keys: ["BrowserBack", "BrowserForward"], modifiers: "any" },
  { keys: ["ArrowLeft", "ArrowRight"], modifiers: "alt" },
  // production only: reload and DevTools
  { keys: ["F5"], modifiers: "any", production: true },
  { keys: ["r"], modifiers: "ctrl", production: true },
  { keys: ["r"], modifiers: "ctrl-shift", production: true },
  { keys: ["F12"], modifiers: "any", production: true },
  { keys: ["i", "j", "c"], modifiers: "ctrl-shift", production: true },
];

function modifiersMatch(event: GuardKey, modifiers: Modifiers): boolean {
  if (modifiers === "any") return true;
  const ctrl = event.ctrlKey && !event.metaKey;
  switch (modifiers) {
    case "none":
      return !event.ctrlKey && !event.shiftKey && !event.altKey && !event.metaKey;
    case "ctrl":
      return ctrl && !event.shiftKey && !event.altKey;
    case "ctrl-shift":
      return ctrl && event.shiftKey && !event.altKey;
    case "shift":
      return event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey;
    case "alt":
      return event.altKey && !event.ctrlKey && !event.shiftKey && !event.metaKey;
  }
}

function keyMatches(event: GuardKey, rule: Rule): boolean {
  const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  if (rule.keys.includes(key)) return true;
  // A non-Latin layout (Cyrillic, Greek) produces another letter on the same
  // physical key; the WebView's accelerators follow the key, so match its code.
  if (event.key.length === 1 && !/^[a-z]$/i.test(event.key) && /^Key[A-Z]$/.test(event.code)) {
    if (rule.keys.includes(event.code.slice(3).toLowerCase())) return true;
  }
  // Numpad 0 resets zoom only with NumLock on; off, Ctrl+Numpad0 is Ctrl+Insert (copy).
  if (event.code === "Numpad0" && event.key !== "0") return false;
  return rule.codes?.includes(event.code) ?? false;
}

/**
 * The guard's decision for one key (pure; `browserGuard.test.ts` walks every
 * key of design-system 6.2). Editing keys (Ctrl+A, C, V, X, Z, Y, Backspace,
 * Delete, arrows, Home, End, PageUp, PageDown) always pass, and so does
 * anything typed through an IME composition.
 */
export function guardDecision(
  event: GuardKey,
  options: BrowserGuardOptions & { windowMenu: boolean },
): GuardDecision {
  if (event.isComposing === true || event.keyCode === 229) return "pass";
  if (
    options.windowMenu &&
    (event.key === " " || event.code === "Space") &&
    modifiersMatch(event, "alt")
  ) {
    return "window-menu";
  }
  for (const rule of RULES) {
    if (rule.production === true && !options.production) continue;
    if (modifiersMatch(event, rule.modifiers) && keyMatches(event, rule)) return "prevent";
  }
  return "pass";
}

let windowMenu: (() => void) | null = null;

/**
 * Registers Hub's window menu (P2A, with custom chrome). While registered,
 * Alt+Space opens it instead of reaching the page; returns the unregistration.
 */
export function registerWindowMenu(open: () => void): () => void {
  windowMenu = open;
  return () => {
    if (windowMenu === open) windowMenu = null;
  };
}

/** Installs the guard on `win`; returns its removal. Install it before any other listener. */
export function installBrowserGuard(win: Window, options: BrowserGuardOptions): () => void {
  const onKeyDown = (event: KeyboardEvent) => {
    const decision = guardDecision(event, { ...options, windowMenu: windowMenu !== null });
    if (decision === "pass") return;
    event.preventDefault();
    if (decision === "window-menu" && !event.repeat) windowMenu?.();
  };
  const onWheel = (event: WheelEvent) => {
    if (event.ctrlKey) event.preventDefault();
  };
  win.addEventListener("keydown", onKeyDown, { capture: true });
  win.addEventListener("wheel", onWheel, { capture: true, passive: false });
  return () => {
    win.removeEventListener("keydown", onKeyDown, { capture: true });
    win.removeEventListener("wheel", onWheel, { capture: true });
  };
}
