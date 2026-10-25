import { describe, expect, it } from "vitest";
import { bindingConflict, bindingFromEvent, DEFAULT_WORKSPACE_BINDINGS, WORKSPACE_COMMANDS } from "./commands";
import { createWorkspaceShortcutStore, parseBindings } from "./shortcutStore";

describe("Workspace shortcut choices", () => {
  it("reserves no existing app key in the chosen defaults", () => {
    for (const command of WORKSPACE_COMMANDS) { const keys = DEFAULT_WORKSPACE_BINDINGS[command]; if (keys) expect(bindingConflict(command, keys, DEFAULT_WORKSPACE_BINDINGS)).toBeNull(); }
    expect(DEFAULT_WORKSPACE_BINDINGS.openAuto).toEqual({ key: "Enter", alt: true });
  });
  it("rejects other commands, Space slots, browser-close and configured push-to-talk", () => {
    expect(bindingConflict("openHorizontal", { key: "Enter", alt: true }, DEFAULT_WORKSPACE_BINDINGS)?.kind).toBe("workspace");
    expect(bindingConflict("openAuto", { key: "9", ctrl: true }, DEFAULT_WORKSPACE_BINDINGS)?.kind).toBe("app");
    expect(bindingConflict("openAuto", { key: "w", ctrl: true }, DEFAULT_WORKSPACE_BINDINGS)?.kind).toBe("reserved");
    expect(bindingConflict("openAuto", { key: "Enter", alt: true }, DEFAULT_WORKSPACE_BINDINGS, { code: "Enter", alt: true, ctrl: false, shift: false, meta: false })?.kind).toBe("voice");
  });
  it("captures the logical Turkish letter and rejects Meta, dead keys and IME", () => {
    const event = { key: "ı", code: "KeyI", ctrlKey: false, altKey: true, shiftKey: true, metaKey: false };
    expect(bindingFromEvent(event)?.key).toBe("ı");
    expect(bindingFromEvent({ ...event, metaKey: true })).toBeNull();
    expect(bindingFromEvent({ ...event, isComposing: true })).toBeNull();
    expect(bindingFromEvent({ ...event, key: "Dead" })).toBeNull();
  });
  it("persists rebinding and clearing separately for each account", () => {
    const values = new Map<string, string>(), storage = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } };
    const store = createWorkspaceShortcutStore(() => storage); store.hydrate("alice");
    expect(store.setBinding("openAuto", { key: "F13" }).ok).toBe(true); expect(store.setBinding("openVertical", null).ok).toBe(true);
    store.hydrate("bob"); expect(store.getSnapshot().bindings.openAuto).toEqual(DEFAULT_WORKSPACE_BINDINGS.openAuto);
    store.hydrate("alice"); expect(store.getSnapshot().bindings.openAuto).toEqual({ key: "F13" }); expect(store.getSnapshot().bindings.openVertical).toBeNull();
    expect(parseBindings(JSON.stringify({ version: 1, bindings: { ...DEFAULT_WORKSPACE_BINDINGS, openHorizontal: { key: "Enter", alt: true } } }))).toBeNull();
  });
});
