// The push-to-talk key (plan slice V9): one non-modifier key, by its
// layout-independent `KeyboardEvent.code`, with any modifiers held with it;
// how a key event matches it; the accelerator string the global-shortcut
// plugin registers for it; and its persistence.
//
// The binding and whether it also works system-wide persist in the
// device's own storage keys, beside the backend's own `voice-settings.json`
// that keeps the devices and whether push-to-talk is on: both name this
// machine's keyboard and devices rather than the account. Every storage access is guarded, like `i18n/localePreference.ts`: a
// missing or throwing storage reads back the defaults.

import { deviceStorage, VOICE_SHORTCUT_KEY, type DeviceStorage } from "../../shared/storage/scopedStorage";

export interface ScopedVoiceKeyBinding {
  /** `KeyboardEvent.code` of the main key, never a modifier. */
  code: string;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
}

export interface ScopedVoiceShortcutPreference {
  binding: ScopedVoiceKeyBinding;
  /** Whether the key also works while another app is focused. */
  global: boolean;
}

/** The key under Escape on most layouts: reachable while talking, and rarely typed. */
export const DEFAULT_SCOPED_VOICE_KEY_BINDING: ScopedVoiceKeyBinding = {
  code: "Backquote",
  ctrl: false,
  alt: false,
  shift: false,
  meta: false,
};

export const DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE: ScopedVoiceShortcutPreference = {
  binding: DEFAULT_SCOPED_VOICE_KEY_BINDING,
  global: false,
};

const MODIFIER_CODES: ReadonlySet<string> = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
  "OSLeft",
  "OSRight",
]);

/** A `KeyboardEvent.code` is ASCII letters and digits only; anything else is not one. */
const KEY_CODE_PATTERN = /^[A-Za-z][A-Za-z0-9]{0,31}$/;

export interface ScopedVoiceKeyEvent {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

/** The binding a pressed key names, or `null` for a modifier alone or a key with no usable code. */
export function scopedVoiceBindingFromEvent(
  event: ScopedVoiceKeyEvent,
): ScopedVoiceKeyBinding | null {
  if (MODIFIER_CODES.has(event.code) || !KEY_CODE_PATTERN.test(event.code)) return null;
  return {
    code: event.code,
    ctrl: event.ctrlKey,
    alt: event.altKey,
    shift: event.shiftKey,
    meta: event.metaKey,
  };
}

/** Whether a key press is exactly the binding: its key with exactly its modifiers. */
export function scopedVoiceBindingMatches(
  binding: ScopedVoiceKeyBinding,
  event: ScopedVoiceKeyEvent,
): boolean {
  return (
    event.code === binding.code &&
    event.ctrlKey === binding.ctrl &&
    event.altKey === binding.alt &&
    event.shiftKey === binding.shift &&
    event.metaKey === binding.meta
  );
}

export function sameScopedVoiceBinding(
  left: ScopedVoiceKeyBinding,
  right: ScopedVoiceKeyBinding,
): boolean {
  return (
    left.code === right.code &&
    left.ctrl === right.ctrl &&
    left.alt === right.alt &&
    left.shift === right.shift &&
    left.meta === right.meta
  );
}

/** The binding as `tauri-plugin-global-shortcut` parses it: modifiers, then the key's own code, joined by `+`. */
export function scopedVoiceAccelerator(binding: ScopedVoiceKeyBinding): string {
  const parts: string[] = [];
  if (binding.ctrl) parts.push("Control");
  if (binding.alt) parts.push("Alt");
  if (binding.shift) parts.push("Shift");
  if (binding.meta) parts.push("Super");
  parts.push(binding.code);
  return parts.join("+");
}

const KEY_SYMBOLS: Readonly<Record<string, string>> = {
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  IntlBackslash: "<",
};

interface LayoutMapKeyboard {
  getLayoutMap?: () => Promise<ReadonlyMap<string, string>>;
}

/** What each key prints on this keyboard's layout, where the webview tells (the Keyboard Map API:
 * WebView2, Android); `null` elsewhere, where caps fall back to the US symbols above. */
let layoutKeys: ReadonlyMap<string, string> | null = null;

/** Reads the keyboard's layout once at start, so a cap shows the key as the user's keyboard prints
 * it (the key under Esc is `"` on a Turkish Q keyboard, not a backtick). */
export async function loadScopedVoiceKeyLayout(): Promise<void> {
  try {
    const keyboard = (navigator as Navigator & { keyboard?: LayoutMapKeyboard }).keyboard;
    layoutKeys = keyboard?.getLayoutMap ? await keyboard.getLayoutMap() : null;
  } catch {
    layoutKeys = null;
  }
}

/** A key's cap: what the layout prints for it, else a letter, digit, symbol or the code itself; named keys (Space, Enter...) are the catalog's `keyName` to translate. */
export function scopedVoiceKeyCap(code: string): string {
  const printed = code.startsWith("Numpad") ? undefined : layoutKeys?.get(code);
  if (printed !== undefined && printed.trim() !== "") return printed.toLocaleUpperCase();
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^Numpad[0-9]$/.test(code)) return `Num ${code.slice(6)}`;
  return KEY_SYMBOLS[code] ?? code;
}


function parseBinding(value: unknown): ScopedVoiceKeyBinding | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  if (
    typeof record.code !== "string" ||
    MODIFIER_CODES.has(record.code) ||
    !KEY_CODE_PATTERN.test(record.code) ||
    typeof record.ctrl !== "boolean" ||
    typeof record.alt !== "boolean" ||
    typeof record.shift !== "boolean" ||
    typeof record.meta !== "boolean"
  ) {
    return null;
  }
  return {
    code: record.code,
    ctrl: record.ctrl,
    alt: record.alt,
    shift: record.shift,
    meta: record.meta,
  };
}

/** The persisted binding and global choice; the defaults when nothing valid is stored or storage throws. */
export function readScopedVoiceShortcutPreference(
  getStorage: () => DeviceStorage = () => deviceStorage,
): ScopedVoiceShortcutPreference {
  try {
    const stored = getStorage().getItem(VOICE_SHORTCUT_KEY);
    if (stored === null) return DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE;
    const parsed: unknown = JSON.parse(stored);
    if (typeof parsed !== "object" || parsed === null) {
      return DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE;
    }
    const record = parsed as Record<string, unknown>;
    const binding = parseBinding(record.binding);
    if (binding === null || typeof record.global !== "boolean") {
      return DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE;
    }
    return { binding, global: record.global };
  } catch {
    return DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE;
  }
}

/** Persists the binding and global choice; losing them to a throwing storage is acceptable, throwing out of here is not. */
export function writeScopedVoiceShortcutPreference(
  preference: ScopedVoiceShortcutPreference,
  getStorage: () => DeviceStorage = () => deviceStorage,
): void {
  try {
    getStorage().setItem(VOICE_SHORTCUT_KEY, JSON.stringify(preference));
  } catch {
    // Storage unavailable: the choice still applies for this session.
  }
}

/** The catalog labels a binding's display needs (`messages.voice`). */
export interface ScopedVoiceKeyLabels {
  modifierCtrl: string;
  modifierAlt: string;
  modifierShift: string;
  modifierMeta: string;
  keyName(code: string, fallback: string): string;
}

/** The binding as the user reads it: its modifiers, then its key, joined by ` + `. */
export function scopedVoiceBindingLabel(
  binding: ScopedVoiceKeyBinding,
  labels: ScopedVoiceKeyLabels,
): string {
  const parts: string[] = [];
  if (binding.ctrl) parts.push(labels.modifierCtrl);
  if (binding.alt) parts.push(labels.modifierAlt);
  if (binding.shift) parts.push(labels.modifierShift);
  if (binding.meta) parts.push(labels.modifierMeta);
  parts.push(labels.keyName(binding.code, scopedVoiceKeyCap(binding.code)));
  return parts.join(" + ");
}
