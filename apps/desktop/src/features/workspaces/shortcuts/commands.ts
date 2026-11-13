import { SHORTCUT_IDS, SHORTCUT_TABLE, type ShortcutKeys } from "../../../app/shell/shortcuts";

export const WORKSPACE_COMMANDS = ["openAuto", "openHorizontal", "openVertical", "toggleFloating", "promote", "closeWindow", "toggleNav"] as const;
export type WorkspaceCommand = (typeof WORKSPACE_COMMANDS)[number];
export type WorkspaceBindings = Record<WorkspaceCommand, ShortcutKeys | null>;
export const DEFAULT_WORKSPACE_BINDINGS: WorkspaceBindings = {
  openAuto: { key: "Enter", alt: true },
  openHorizontal: { key: "h", alt: true, shift: true },
  openVertical: { key: "v", alt: true, shift: true },
  toggleFloating: { key: "f", alt: true, shift: true },
  promote: null,
  closeWindow: null,
  toggleNav: { key: "b", alt: true, shift: true },
};
export const WORKSPACE_COMMAND_LABELS: Record<"en" | "tr", Record<WorkspaceCommand, string>> = {
  en: { openAuto: "Open chat · best fit", openHorizontal: "Open chat · side by side", openVertical: "Open chat · above / below", toggleFloating: "Float / tile chat", promote: "Promote / restore chat", closeWindow: "Close chat window", toggleNav: "Show / hide the canvas column" },
  tr: { openAuto: "Sohbet aç · uygun yön", openHorizontal: "Sohbet aç · yan yana", openVertical: "Sohbet aç · alt alta", toggleFloating: "Sohbeti serbest bırak / yerine oturt", promote: "Sohbeti öne al / önceki düzene dön", closeWindow: "Sohbet penceresini kapat", toggleNav: "Kanvas s\u00fctununu g\u00f6ster / gizle" },
};
export interface CapturedWorkspaceKey { key: string; code: string; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean; isComposing?: boolean; getModifierState?(key: string): boolean }
const MODIFIERS = new Set(["Control", "Alt", "Shift", "Meta", "AltGraph", "OS", "CapsLock", "Unidentified", "Dead"]);
export function bindingFromEvent(event: CapturedWorkspaceKey): ShortcutKeys | null {
  if (event.isComposing || event.metaKey || event.getModifierState?.("AltGraph") || MODIFIERS.has(event.key)) return null;
  let key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  if (/^Digit[0-9]$/.test(event.code)) key = event.code.slice(5);
  else if (/^Key[A-Z]$/.test(event.code) && !/\p{Script=Latin}/u.test(event.key)) key = event.code.slice(3).toLowerCase();
  if (!key || key.length > 64) return null;
  return { key, ...(event.ctrlKey ? { ctrl: true } : {}), ...(event.altKey ? { alt: true } : {}), ...(event.shiftKey ? { shift: true } : {}) };
}
export function sameBinding(a: ShortcutKeys, b: ShortcutKeys): boolean {
  return a.key.toLowerCase() === b.key.toLowerCase() && Boolean(a.ctrl) === Boolean(b.ctrl) && Boolean(a.alt) === Boolean(b.alt) && Boolean(a.shift) === Boolean(b.shift);
}
export interface VoiceBinding { code: string; ctrl: boolean; alt: boolean; shift: boolean; meta: boolean }
function voiceKeys(binding: VoiceBinding): ShortcutKeys | null {
  if (binding.meta) return null;
  const key = /^Key[A-Z]$/.test(binding.code) ? binding.code.slice(3).toLowerCase() : /^Digit[0-9]$/.test(binding.code) ? binding.code.slice(5)
    : ({ Space: " ", Backquote: "`", Comma: ",", Period: ".", Slash: "/", Minus: "-", Equal: "=" } as Record<string, string>)[binding.code] ?? binding.code;
  return { key, ctrl: binding.ctrl, alt: binding.alt, shift: binding.shift };
}
export type BindingConflict = { kind: "workspace"; command: WorkspaceCommand } | { kind: "app"; id: string } | { kind: "voice" } | { kind: "reserved" };
/** Reserved defaults include browser/window controls; Workspace bindings are never global. */
export function bindingConflict(command: WorkspaceCommand, binding: ShortcutKeys, bindings: WorkspaceBindings, pushToTalk?: VoiceBinding): BindingConflict | null {
  const key = binding.key.toLowerCase();
  if ((!binding.ctrl && !binding.alt && (key.length === 1 || ["enter", "escape", "tab", "backspace", "delete"].includes(key)))
    || (binding.alt && ["f4", "tab", "escape", " "].includes(key))
    || (binding.ctrl && ["w", "t", "n", "r", "l", "j", "f4", "escape"].includes(key))
    || ["f5", "f11"].includes(key)) return { kind: "reserved" };
  for (const candidate of WORKSPACE_COMMANDS) if (candidate !== command && bindings[candidate] && sameBinding(binding, bindings[candidate]!)) return { kind: "workspace", command: candidate };
  for (const id of SHORTCUT_IDS) {
    const entry = SHORTCUT_TABLE[id];
    for (const keys of entry.display ?? []) {
      if (sameBinding(binding, keys)) return { kind: "app", id };
      if (entry.range) for (let n = Number(entry.range.from); n <= Number(entry.range.to); n++) if (sameBinding(binding, { ...keys, key: String(n) })) return { kind: "app", id };
    }
  }
  const voice = pushToTalk && voiceKeys(pushToTalk);
  return voice && sameBinding(binding, voice) ? { kind: "voice" } : null;
}
export function parseBinding(input: unknown): ShortcutKeys | null | false {
  if (input === null) return null;
  if (typeof input !== "object" || input === null || Array.isArray(input)) return false;
  const value = input as Record<string, unknown>;
  if (typeof value.key !== "string" || !value.key || value.key.length > 64 || MODIFIERS.has(value.key)
    || [value.ctrl, value.alt, value.shift].some(flag => flag !== undefined && typeof flag !== "boolean") || value.meta !== undefined) return false;
  return { key: value.key.length === 1 ? value.key.toLowerCase() : value.key, ...(value.ctrl ? { ctrl: true } : {}), ...(value.alt ? { alt: true } : {}), ...(value.shift ? { shift: true } : {}) };
}
