import { describe, expect, it, vi } from "vitest";

import {
  isShortcutListed,
  SHORTCUT_IDS,
  SHORTCUT_TABLE,
  createShortcutRegistry,
  matchesShortcut,
  shortcutKeyNames,
  type ShortcutEvent,
} from "./shortcuts";

function key(init: Partial<ShortcutEvent> & { key: string }): ShortcutEvent {
  return {
    code: "",
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    metaKey: false,
    target: null,
    preventDefault: vi.fn(),
    ...init,
  };
}

describe("shortcut matching", () => {
  it("matches exact modifiers only", () => {
    expect(matchesShortcut(key({ key: "k", ctrlKey: true }), { key: "k", ctrl: true })).toBe(true);
    expect(matchesShortcut(key({ key: "K", ctrlKey: true, shiftKey: true }), { key: "k", ctrl: true })).toBe(false);
    expect(matchesShortcut(key({ key: "k" }), { key: "k", ctrl: true })).toBe(false);
    expect(matchesShortcut(key({ key: "k", ctrlKey: true, metaKey: true }), { key: "k", ctrl: true })).toBe(false);
  });

  it("follows the physical key on other layouts and under Shift", () => {
    expect(matchesShortcut(key({ key: "\u043b", code: "KeyK", ctrlKey: true }), { key: "k", ctrl: true })).toBe(true);
    expect(matchesShortcut(key({ key: "M", code: "KeyM", ctrlKey: true, shiftKey: true }), { key: "m", ctrl: true, shift: true })).toBe(true);
    expect(matchesShortcut(key({ key: "!", code: "Digit1", ctrlKey: true }), { key: "1", ctrl: true })).toBe(true);
    expect(matchesShortcut(key({ key: "\u00e7", code: "Comma", ctrlKey: true }), { key: ",", ctrl: true })).toBe(true);
    expect(matchesShortcut(key({ key: "*", code: "Slash", ctrlKey: true }), { key: "/", ctrl: true })).toBe(true);
  });

  it("keeps a Latin layout's letters: Turkish-F's A on the KeyF position is A, never F", () => {
    const turkishA = key({ key: "a", code: "KeyF", ctrlKey: true });
    expect(matchesShortcut(turkishA, { key: "a", ctrl: true })).toBe(true);
    expect(matchesShortcut(turkishA, { key: "f", ctrl: true })).toBe(false);
    const turkishG = key({ key: "\u011f", code: "KeyG", ctrlKey: true });
    expect(matchesShortcut(turkishG, { key: "g", ctrl: true })).toBe(false);
  });
});

describe("shortcut registry", () => {
  it("keeps editing keys with an editable target unless the shortcut opts in", () => {
    const registry = createShortcutRegistry();
    const palette = vi.fn();
    const plain = vi.fn();
    registry.register({ scope: "shell", id: "palette", keys: [{ key: "k", ctrl: true }], editable: true, run: palette });
    registry.register({ scope: "shell", id: "plain", keys: [{ key: "ArrowUp" }], run: plain });
    const inField = { editable: true, modal: false, capturing: false };
    expect(registry.dispatch(key({ key: "k", ctrlKey: true }), inField)).toBe(true);
    expect(registry.dispatch(key({ key: "ArrowUp" }), inField)).toBe(false);
    expect(palette).toHaveBeenCalledOnce();
    expect(plain).not.toHaveBeenCalled();
    expect(registry.dispatch(key({ key: "ArrowUp" }), { editable: false, modal: false, capturing: false })).toBe(true);
    expect(plain).toHaveBeenCalledOnce();
  });

  it("never matches during IME composition, and only opted-in shortcuts run under a modal", () => {
    const registry = createShortcutRegistry();
    const run = vi.fn();
    registry.register({ scope: "shell", id: "settings", keys: [{ key: ",", ctrl: true }], editable: true, run });
    const context = { editable: false, modal: false, capturing: false };
    expect(registry.dispatch(key({ key: ",", ctrlKey: true, isComposing: true }), context)).toBe(false);
    expect(registry.dispatch(key({ key: "Process", code: "Comma", ctrlKey: true, keyCode: 229 }), context)).toBe(false);
    expect(registry.dispatch(key({ key: ",", ctrlKey: true }), { editable: false, modal: true, capturing: false })).toBe(false);
    expect(run).not.toHaveBeenCalled();
  });

  it("prefers the newest registration and lets a declining handler pass the key on", () => {
    const registry = createShortcutRegistry();
    const older = vi.fn(() => true);
    const newer = vi.fn(() => false);
    registry.register({ scope: "shell", id: "search", keys: [{ key: "f", ctrl: true }], editable: true, run: older });
    const unregister = registry.register({ scope: "shell", id: "search", keys: [{ key: "f", ctrl: true }], editable: true, run: newer });
    const event = key({ key: "f", ctrlKey: true });
    expect(registry.dispatch(event, { editable: false, modal: false, capturing: false })).toBe(true);
    expect(newer).toHaveBeenCalledOnce();
    expect(older).toHaveBeenCalledOnce();
    expect(event.preventDefault).toHaveBeenCalledOnce();
    unregister();
    expect(registry.ids()).toEqual(["search"]);
  });

  it("orders by scope before recency, so a route beats a shell default whichever registered first", () => {
    const registry = createShortcutRegistry();
    const route = vi.fn();
    const shell = vi.fn();
    const layer = vi.fn(() => false);
    registry.register({ scope: "route", id: "mute", keys: [{ key: "m", ctrl: true, shift: true }], run: route });
    registry.register({ scope: "shell", id: "mute", keys: [{ key: "m", ctrl: true, shift: true }], run: shell });
    registry.register({ scope: "layer", id: "mute", keys: [{ key: "m", ctrl: true, shift: true }], run: layer });
    expect(registry.dispatch(key({ key: "m", ctrlKey: true, shiftKey: true }), { editable: false, modal: false, capturing: false })).toBe(true);
    expect(layer).toHaveBeenCalledOnce();
    expect(route).toHaveBeenCalledOnce();
    expect(shell).not.toHaveBeenCalled();
  });

  it("runs nothing while a capture surface records keys", () => {
    const registry = createShortcutRegistry();
    const run = vi.fn();
    registry.register({ scope: "shell", id: "palette", keys: [{ key: "k", ctrl: true }], editable: true, modal: true, run });
    const event = key({ key: "k", ctrlKey: true });
    expect(registry.dispatch(event, { editable: false, modal: false, capturing: true })).toBe(false);
    expect(run).not.toHaveBeenCalled();
    expect(event.preventDefault).not.toHaveBeenCalled();
  });

  // Test round 1, T30: while the app lock covers the app, the lock screen owns the keyboard.
  it("runs nothing while the app lock covers the app, not even a key that works in text fields and dialogs", () => {
    const registry = createShortcutRegistry();
    const palette = vi.fn();
    const mute = vi.fn();
    registry.register({ scope: "shell", id: "palette", keys: [{ key: "k", ctrl: true }], editable: true, modal: true, run: palette });
    registry.register({ scope: "layer", id: "mute", keys: [{ key: "m", ctrl: true, shift: true }], editable: true, modal: true, run: mute });
    const locked = { editable: true, modal: true, capturing: false, locked: true };
    const event = key({ key: "k", ctrlKey: true });
    expect(registry.dispatch(event, locked)).toBe(false);
    expect(registry.dispatch(key({ key: "m", ctrlKey: true, shiftKey: true }), locked)).toBe(false);
    expect(palette).not.toHaveBeenCalled();
    expect(mute).not.toHaveBeenCalled();
    // The key is left alone for the lock screen's own field.
    expect(event.preventDefault).not.toHaveBeenCalled();
    // The same keys run again once the app is unlocked.
    expect(registry.dispatch(key({ key: "k", ctrlKey: true }), { ...locked, locked: false })).toBe(true);
    expect(palette).toHaveBeenCalledOnce();
  });

  it("lets a Ctrl+L that locks nothing (no app password) pass on unhandled", () => {
    const registry = createShortcutRegistry();
    let passwordSet = false;
    const lock = vi.fn(() => {
      if (!passwordSet) return false;
      return true;
    });
    registry.register({ scope: "shell", id: "lock", keys: [{ key: "l", ctrl: true }], editable: true, modal: true, run: lock });
    const context = { editable: true, modal: false, capturing: false, locked: false };
    const without = key({ key: "l", ctrlKey: true });
    expect(registry.dispatch(without, context)).toBe(false);
    expect(without.preventDefault).not.toHaveBeenCalled();
    passwordSet = true;
    const withPassword = key({ key: "l", ctrlKey: true });
    expect(registry.dispatch(withPassword, context)).toBe(true);
    expect(withPassword.preventDefault).toHaveBeenCalled();
  });

  it("skips auto-repeat unless asked", () => {
    const registry = createShortcutRegistry();
    const run = vi.fn();
    registry.register({ scope: "shell", id: "nextSpace", keys: [{ key: "ArrowDown", ctrl: true, alt: true }], run });
    const context = { editable: false, modal: false, capturing: false };
    registry.dispatch(key({ key: "ArrowDown", ctrlKey: true, altKey: true, repeat: true }), context);
    expect(run).not.toHaveBeenCalled();
  });
});

describe("shortcut table", () => {
  it("lists every shortcut of design-system 8.4 once, in a group", () => {
    expect(new Set(SHORTCUT_IDS).size).toBe(SHORTCUT_IDS.length);
    for (const id of SHORTCUT_IDS) expect(SHORTCUT_TABLE[id].group).toMatch(/navigation|messages|voice|general/);
  });

  it("has Ctrl+L to lock the app in the general group, listed only with an app password", () => {
    expect(SHORTCUT_TABLE.lock).toEqual({ group: "general", display: [{ key: "l", ctrl: true }] });
    expect(isShortcutListed("lock", false)).toBe(false);
    expect(isShortcutListed("lock", true)).toBe(true);
    for (const id of SHORTCUT_IDS.filter((candidate) => candidate !== "lock")) {
      expect(isShortcutListed(id, false)).toBe(true);
    }
  });

  it("names keys from the catalog, never by uppercasing in script", () => {
    const names = { ctrl: "Ctrl", alt: "Alt", shift: "Shift", keys: { m: "M", ArrowUp: "Up" } };
    expect(shortcutKeyNames({ key: "m", ctrl: true, shift: true }, names)).toEqual(["Ctrl", "Shift", "M"]);
    expect(shortcutKeyNames({ key: "ArrowUp", ctrl: true, alt: true }, names)).toEqual(["Ctrl", "Alt", "Up"]);
  });
});
