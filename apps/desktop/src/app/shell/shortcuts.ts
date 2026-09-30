// The one shortcut registry (design-system 8.4). A single capture-phase
// `keydown` listener on the window, installed after the browser-surface
// guard (which only prevents defaults, so every key still arrives here),
// matches the registered shortcuts. IME composition never matches (keyCode
// 229 or `isComposing`). In an editable target (inputs, text areas,
// contenteditable) only shortcuts registered with `editable: true` run, so
// plain keys, Enter and the editing combinations stay with the editor.
// While a modal is open only shortcuts registered with `modal: true` run.
// While a capture surface records keys (the push-to-talk recorder, which
// sets `data-scope="shortcut-recorder"` and `data-state="listening"`) no
// app shortcut runs: every key goes to the recorder. Nor does any while the
// app lock covers the app (locked, or the lock not known yet; test round 1,
// T30): the lock screen owns the keyboard.
//
// Precedence is explicit: a matching `layer` shortcut beats a `route` one,
// which beats a `shell` default; within a scope the newest registration
// wins. So a route overrides a shell key however it was reached, and
// whichever of the two mounted first.
// The table below is what the shortcuts dialog and Settings list, with the
// catalog's localized key names; features register handlers for the ids
// they own (Ctrl+F, the channel keys) and the shell registers the rest.

import { appLockCovers } from "../../features/lock/appLockStore";
import { layerStack } from "../../shared/ui/overlay/layerStack";

/** One key combination. Letters match the produced key or, on a non-Latin layout, the physical key. */
export interface ShortcutKeys {
  /** A `KeyboardEvent.key` value ("k", "ArrowUp", "F6", "/", ","). */
  key: string;
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
}

export type ShortcutGroup = "navigation" | "messages" | "voice" | "general";

/** The shortcuts of design-system 8.4, in the dialog's order. */
export const SHORTCUT_IDS = [
  "palette",
  "search",
  "previousSpace",
  "nextSpace",
  "spaceByNumber",
  "previousChannel",
  "nextChannel",
  "previousUnread",
  "nextUnread",
  "nextRegion",
  "previousRegion",
  "newestToast",
  "settings",
  "lock",
  "shortcuts",
  "windowMenu",
  "contextMenu",
  "closeLayer",
  "editLast",
  "sharedContent",
  "mute",
  "deafen",
  "pushToTalk",
] as const;

export type ShortcutId = (typeof SHORTCUT_IDS)[number];

export interface ShortcutEntry {
  group: ShortcutGroup;
  /** The combinations shown in the dialog; `null` for a key the user chooses (push-to-talk). */
  display: readonly ShortcutKeys[] | null;
  /** The dialog shows the range "Ctrl+1 to 9" instead of one combination. */
  range?: { from: string; to: string };
}

export const SHORTCUT_TABLE: Readonly<Record<ShortcutId, ShortcutEntry>> = {
  palette: { group: "general", display: [{ key: "k", ctrl: true }] },
  search: { group: "general", display: [{ key: "f", ctrl: true }] },
  previousSpace: { group: "navigation", display: [{ key: "ArrowUp", ctrl: true, alt: true }] },
  nextSpace: { group: "navigation", display: [{ key: "ArrowDown", ctrl: true, alt: true }] },
  spaceByNumber: { group: "navigation", display: [{ key: "1", ctrl: true }], range: { from: "1", to: "9" } },
  previousChannel: { group: "navigation", display: [{ key: "ArrowUp", alt: true }] },
  nextChannel: { group: "navigation", display: [{ key: "ArrowDown", alt: true }] },
  previousUnread: { group: "navigation", display: [{ key: "ArrowUp", alt: true, shift: true }] },
  nextUnread: { group: "navigation", display: [{ key: "ArrowDown", alt: true, shift: true }] },
  nextRegion: { group: "navigation", display: [{ key: "F6" }] },
  previousRegion: { group: "navigation", display: [{ key: "F6", shift: true }] },
  newestToast: { group: "general", display: [{ key: "F8" }] },
  settings: { group: "general", display: [{ key: ",", ctrl: true }] },
  lock: { group: "general", display: [{ key: "l", ctrl: true }] },
  shortcuts: { group: "general", display: [{ key: "/", ctrl: true }] },
  windowMenu: { group: "general", display: [{ key: " ", alt: true }] },
  contextMenu: { group: "general", display: [{ key: "F10", shift: true }] },
  closeLayer: { group: "general", display: [{ key: "Escape" }] },
  editLast: { group: "messages", display: [{ key: "ArrowUp" }] },
  sharedContent: { group: "messages", display: [{ key: "f", ctrl: true, shift: true }] },
  mute: { group: "voice", display: [{ key: "m", ctrl: true, shift: true }] },
  deafen: { group: "voice", display: [{ key: "d", ctrl: true, shift: true }] },
  pushToTalk: { group: "voice", display: null },
};

export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = ["navigation", "messages", "voice", "general"];

/** Whether the dialog lists `id`: Ctrl+L locks only with an app password, so without one it is not listed either. */
export function isShortcutListed(id: ShortcutId, passwordSet: boolean): boolean {
  return id !== "lock" || passwordSet;
}

/** A registered handler. */
/** Who registers a shortcut, in rising precedence. */
export type ShortcutScope = "shell" | "route" | "layer";

const SCOPE_RANK: Readonly<Record<ShortcutScope, number>> = { shell: 0, route: 1, layer: 2 };

export interface ShortcutDef {
  id: ShortcutId | (string & {});
  /** `shell` for the frame's defaults, `route` for a view's keys, `layer` for an open surface's. */
  scope: ShortcutScope;
  keys: readonly ShortcutKeys[];
  /** Also runs while focus is in an editable target. */
  editable?: boolean;
  /** Also runs while a modal is open. */
  modal?: boolean;
  /** Also runs for auto-repeated key presses. */
  repeat?: boolean;
  /** Handles the key; returning `false` lets it pass on unhandled. */
  run(event: ShortcutEvent, keys: ShortcutKeys): boolean | void;
}

/** The fields of a key event the registry reads. */
export interface ShortcutEvent {
  key: string;
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  repeat?: boolean;
  isComposing?: boolean;
  keyCode?: number;
  target: EventTarget | null;
  preventDefault(): void;
}

const CODE_FOR_KEY: Readonly<Record<string, string>> = {
  "/": "Slash",
  ",": "Comma",
  " ": "Space",
};

/** Whether `event` is exactly the combination `keys` (pure). */
export function matchesShortcut(event: Omit<ShortcutEvent, "target" | "preventDefault">, keys: ShortcutKeys): boolean {
  if (event.metaKey) return false;
  if (event.ctrlKey !== (keys.ctrl === true)) return false;
  if (event.altKey !== (keys.alt === true)) return false;
  if (event.shiftKey !== (keys.shift === true)) return false;
  const produced = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  if (produced === keys.key) return true;
  // A non-Latin layout (Cyrillic, Greek...) produces another letter on the same physical key;
  // a Latin one (Turkish-F) means the letter it produces, never the key's QWERTY position.
  const latin = event.key.length === 1 && /\p{Script=Latin}/u.test(event.key);
  if (!latin && /^[a-z]$/.test(keys.key) && event.code === `Key${keys.key.toUpperCase()}`) return true;
  // Digits and punctuation keep their physical key under Shift and other layouts.
  if (/^[0-9]$/.test(keys.key) && event.code === `Digit${keys.key}`) return true;
  const code = CODE_FOR_KEY[keys.key];
  return code !== undefined && event.code === code;
}

/** Inputs, text areas and contenteditable elements keep what belongs to editing. */
export function isEditableTarget(target: EventTarget | null): boolean {
  if (typeof HTMLElement === "undefined" || !(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement) return !target.readOnly;
  if (target instanceof HTMLInputElement) {
    return !["button", "checkbox", "radio", "range", "submit", "reset", "file", "color"].includes(target.type);
  }
  return false;
}

export interface ShortcutContext {
  editable: boolean;
  modal: boolean;
  /** A capture surface is recording keys: nothing runs. */
  capturing: boolean;
  /** The app lock covers the app: nothing runs. */
  locked?: boolean;
}

/** The capture surfaces that suspend app shortcuts while they record. */
const CAPTURING = '[data-scope="shortcut-recorder"][data-state="listening"]';

/** Whether `target` is inside a capture surface that is recording keys. */
export function isCapturingTarget(target: EventTarget | null): boolean {
  return typeof Element !== "undefined" && target instanceof Element && target.closest(CAPTURING) !== null;
}

export interface ShortcutRegistry {
  register(def: ShortcutDef): () => void;
  /** Runs the matching shortcut of the highest scope, newest first; returns whether one handled the key. */
  dispatch(event: ShortcutEvent, context: ShortcutContext): boolean;
  /** The registered ids, newest last. */
  ids(): string[];
}

export function createShortcutRegistry(): ShortcutRegistry {
  const defs: ShortcutDef[] = [];
  return {
    register(def) {
      defs.push(def);
      return () => {
        const index = defs.indexOf(def);
        if (index !== -1) defs.splice(index, 1);
      };
    },
    dispatch(event, context) {
      if (context.locked === true || context.capturing) return false;
      if (event.isComposing === true || event.keyCode === 229) return false;
      // The highest scope wins, then the newest registration (a route's Ctrl+F over a default).
      const ordered = defs
        .map((def, index) => ({ def, index }))
        .sort((a, b) => SCOPE_RANK[b.def.scope] - SCOPE_RANK[a.def.scope] || b.index - a.index);
      for (const { def } of ordered) {
        if (context.editable && def.editable !== true) continue;
        if (context.modal && def.modal !== true) continue;
        if (event.repeat === true && def.repeat !== true) continue;
        const keys = def.keys.find((candidate) => matchesShortcut(event, candidate));
        if (keys === undefined) continue;
        if (def.run(event, keys) === false) continue;
        event.preventDefault();
        return true;
      }
      return false;
    },
    ids: () => defs.map((def) => String(def.id)),
  };
}

const registry = createShortcutRegistry();
let listening: (() => void) | null = null;

function listen(): void {
  if (listening !== null || typeof window === "undefined") return;
  const onKeyDown = (event: KeyboardEvent) => {
    registry.dispatch(event, {
      editable: isEditableTarget(event.target),
      modal: layerStack.modalDepth() > 0,
      capturing: isCapturingTarget(event.target),
      locked: appLockCovers(),
    });
  };
  window.addEventListener("keydown", onKeyDown, { capture: true });
  listening = () => window.removeEventListener("keydown", onKeyDown, { capture: true });
}

/** Registers `def` with the app's registry; returns the unregistration. */
export function registerShortcut(def: ShortcutDef): () => void {
  listen();
  const unregister = registry.register(def);
  return () => {
    unregister();
    if (registry.ids().length === 0) {
      listening?.();
      listening = null;
    }
  };
}

/** The localized names of one combination, for `HubKbd` ("Ctrl", "Shift", "M"). */
export function shortcutKeyNames(
  keys: ShortcutKeys,
  names: { ctrl: string; alt: string; shift: string; keys: Readonly<Record<string, string>> },
): string[] {
  const parts: string[] = [];
  if (keys.ctrl === true) parts.push(names.ctrl);
  if (keys.alt === true) parts.push(names.alt);
  if (keys.shift === true) parts.push(names.shift);
  parts.push(names.keys[keys.key] ?? keys.key);
  return parts;
}
