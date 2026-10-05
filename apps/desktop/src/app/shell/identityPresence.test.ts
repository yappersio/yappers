import { describe, expect, it, vi } from "vitest";
import { shellMessages } from "../../i18n/catalogs/en/shell";
import { createPresenceSettingsStore } from "../../features/settings/presenceSettingsStore";
import { identityPresence, identityPresenceMenu } from "./identityPresence";

function statusChoices(entries: ReturnType<typeof identityPresenceMenu>) {
  const scope = entries[0];
  if (scope.kind !== "group") throw new Error("Missing device scope");
  const choices = scope.items[0];
  if (choices.kind !== "radio-group") throw new Error("Missing status choices");
  return choices;
}

describe("identity device presence", () => {
  it("distinguishes shown, invisible and disconnected without claiming unknown settings are online", () => {
    const shown = { shareStatus: true, typingIndicators: true };
    const hidden = { ...shown, shareStatus: false };
    expect(identityPresence(true, shown)).toBe("online");
    expect(identityPresence(true, hidden)).toBe("invisible");
    expect(identityPresence(false, shown)).toBe("offline");
    expect(identityPresence(false, hidden)).toBe("offline");
    expect(identityPresence(null, shown)).toBe("unknown");
    expect(identityPresence(true, null)).toBe("unknown");
    // While the settings are read, the dot shows the network's own state.
    expect(identityPresence(true, null, false, true)).toBe("online");
    expect(identityPresence(false, null, false, true)).toBe("offline");
    expect(identityPresence(null, null, false, true)).toBe("unknown");
    // Failed native readback cannot turn cached pre-write settings into a current truth.
    expect(identityPresence(true, shown, true)).toBe("unknown");
    expect(identityPresence(true, hidden, true)).toBe("unknown");
    expect(identityPresence(false, shown, true)).toBe("offline");
  });
  it("uses the same pending settings as Privacy while preserving the typing choice", async () => {
    let complete!: (value: { shareStatus: boolean; typingIndicators: boolean }) => void;
    const write = vi.fn(() => new Promise<{ shareStatus: boolean; typingIndicators: boolean }>((resolve) => { complete = resolve; }));
    const store = createPresenceSettingsStore({ read: async () => ({ shareStatus: true, typingIndicators: false }), write, changed: () => {} });
    await store.getState().load();
    const menu = identityPresenceMenu(shellMessages.identity, store.getState().settings, store.getState().update);
    const group = statusChoices(menu);
    group.onValueChange("invisible");
    expect(write).toHaveBeenCalledWith({ shareStatus: false, typingIndicators: false });
    expect(identityPresence(true, store.getState().pending ?? store.getState().settings)).toBe("invisible");
    complete({ shareStatus: false, typingIndicators: false });
    await Promise.resolve(); await Promise.resolve();
    expect(store.getState().settings).toEqual({ shareStatus: false, typingIndicators: false });
    store.getState().update({ shareStatus: true });
    expect(identityPresence(true, store.getState().pending ?? store.getState().settings)).toBe("online");
    complete({ shareStatus: true, typingIndicators: false });
    await Promise.resolve(); await Promise.resolve();
  });
  it("disables unread choices, offers retry only after a failed read, and ignores invalid radio values", () => {
    const update = vi.fn(), retry = vi.fn();
    const entries = identityPresenceMenu(shellMessages.identity, null, update, retry);
    const group = statusChoices(entries);
    expect(group.items.every((item) => item.disabled)).toBe(true);
    group.onValueChange("online"); expect(update).not.toHaveBeenCalled();
    const retryItem = entries[1];
    if (retryItem.kind !== undefined && retryItem.kind !== "item") throw new Error("Missing retry");
    retryItem.onSelect(); expect(retry).toHaveBeenCalledOnce();
    const ready = statusChoices(identityPresenceMenu(shellMessages.identity, { shareStatus: true, typingIndicators: true }, update));
    ready.onValueChange("anything"); expect(update).not.toHaveBeenCalled();
  });
});
