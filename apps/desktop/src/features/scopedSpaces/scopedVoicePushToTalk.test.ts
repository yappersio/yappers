import { describe, expect, it, vi } from "vitest";

import type { GlobalShortcutState } from "../../bridge/globalShortcutBridge";

import type { ScopedVoiceKeyBinding } from "./scopedVoiceKeyBinding";
import {
  createScopedVoicePushToTalk,
  type ScopedVoiceGlobalShortcutStatus,
  type ScopedVoiceKeyTarget,
} from "./scopedVoicePushToTalk";

const CTRL_V: ScopedVoiceKeyBinding = {
  code: "KeyV",
  ctrl: true,
  alt: false,
  shift: false,
  meta: false,
};
const F8: ScopedVoiceKeyBinding = {
  code: "F8",
  ctrl: false,
  alt: false,
  shift: false,
  meta: false,
};

/** A stand-in for the window: records listeners and fires plain key events at them. */
function fakeWindow() {
  const listeners = new Map<string, Set<(event: Event) => void>>();
  const target: ScopedVoiceKeyTarget = {
    addEventListener(type, listener) {
      const set = listeners.get(type) ?? new Set<(event: Event) => void>();
      set.add(listener);
      listeners.set(type, set);
    },
    removeEventListener(type, listener) {
      listeners.get(type)?.delete(listener);
    },
  };
  function fire(type: string, event: Partial<KeyboardEvent> = {}) {
    const full = {
      type,
      code: "",
      repeat: false,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
      metaKey: false,
      ...event,
    };
    for (const listener of listeners.get(type) ?? []) listener(full as unknown as Event);
  }
  function count() {
    let total = 0;
    for (const set of listeners.values()) total += set.size;
    return total;
  }
  return { target, fire, count };
}

function setup(register: (accelerator: string) => Promise<void> = () => Promise.resolve()) {
  const host = fakeWindow();
  const transmit = vi.fn<(held: boolean) => void>();
  const statuses: ScopedVoiceGlobalShortcutStatus[] = [];
  const handlers = new Map<string, (state: GlobalShortcutState) => void>();
  const registerGlobal = vi.fn(
    (accelerator: string, onEvent: (state: GlobalShortcutState) => void) => {
      handlers.set(accelerator, onEvent);
      return register(accelerator);
    },
  );
  const unregisterGlobal = vi.fn((_accelerator: string) => Promise.resolve());
  const controller = createScopedVoicePushToTalk({
    keyTarget: host.target,
    registerGlobal,
    unregisterGlobal,
    setTransmit: transmit,
    onGlobalStatus: (status) => statuses.push(status),
  });
  return { host, transmit, statuses, handlers, registerGlobal, unregisterGlobal, controller };
}

/** Lets the registration promise settle. */
async function settle() {
  await Promise.resolve();
  await Promise.resolve();
}

describe("push to talk in the window", () => {
  it("holds the transmit gate while the key is held and closes it on release", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: false });

    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    expect(transmit).toHaveBeenLastCalledWith(true);
    // Auto-repeat while held sends nothing more.
    host.fire("keydown", { code: "KeyV", ctrlKey: true, repeat: true });
    expect(transmit).toHaveBeenCalledTimes(1);

    host.fire("keyup", { code: "KeyV" });
    expect(transmit).toHaveBeenLastCalledWith(false);
    expect(transmit).toHaveBeenCalledTimes(2);
  });

  it("ignores other keys and the key without its modifiers", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: false });
    host.fire("keydown", { code: "KeyV" });
    host.fire("keydown", { code: "KeyB", ctrlKey: true });
    host.fire("keyup", { code: "KeyB" });
    expect(transmit).not.toHaveBeenCalled();
  });

  it("closes the gate when the window loses focus with the key held", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: false });
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    host.fire("blur");
    expect(transmit.mock.calls).toEqual([[true], [false]]);
  });

  it("listens only while active, and closes a held gate when it stops", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: false, binding: CTRL_V, global: false });
    expect(host.count()).toBe(0);
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    expect(transmit).not.toHaveBeenCalled();

    controller.configure({ active: true, binding: CTRL_V, global: false });
    expect(host.count()).toBe(3);
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    controller.configure({ active: false, binding: CTRL_V, global: false });
    expect(transmit.mock.calls).toEqual([[true], [false]]);
    expect(host.count()).toBe(0);
  });

  it("follows a new binding at once", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: false });
    controller.configure({ active: true, binding: F8, global: false });
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    expect(transmit).not.toHaveBeenCalled();
    host.fire("keydown", { code: "F8" });
    expect(transmit).toHaveBeenLastCalledWith(true);
  });
});

describe("push to talk as a global shortcut", () => {
  it("registers the key while active and lets its presses and releases drive the gate", async () => {
    const { transmit, statuses, handlers, registerGlobal, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: true });
    expect(registerGlobal).toHaveBeenCalledWith("Control+KeyV", expect.any(Function));
    await settle();
    expect(statuses.at(-1)).toBe("registered");

    handlers.get("Control+KeyV")?.("pressed");
    expect(transmit).toHaveBeenLastCalledWith(true);
    handlers.get("Control+KeyV")?.("released");
    expect(transmit).toHaveBeenLastCalledWith(false);
  });

  it("sends one hold and one release when the window and the shortcut both hear the key", async () => {
    const { host, transmit, handlers, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: true });
    await settle();
    handlers.get("Control+KeyV")?.("pressed");
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    host.fire("keyup", { code: "KeyV" });
    expect(transmit.mock.calls).toEqual([[true]]);
    handlers.get("Control+KeyV")?.("released");
    expect(transmit.mock.calls).toEqual([[true], [false]]);
  });

  it("falls back to the window and says so when the key cannot be registered", async () => {
    const { host, transmit, statuses, controller } = setup(() =>
      Promise.reject(new Error("HotKey already registered")),
    );
    controller.configure({ active: true, binding: CTRL_V, global: true });
    await settle();
    expect(statuses.at(-1)).toBe("failed");

    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    expect(transmit).toHaveBeenLastCalledWith(true);
    host.fire("keyup", { code: "KeyV" });
    expect(transmit).toHaveBeenLastCalledWith(false);
  });

  it("moves the registration to a new key and releases it when push to talk stops", async () => {
    const { statuses, registerGlobal, unregisterGlobal, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: true });
    await settle();
    controller.configure({ active: true, binding: F8, global: true });
    expect(unregisterGlobal).toHaveBeenCalledWith("Control+KeyV");
    expect(registerGlobal).toHaveBeenLastCalledWith("F8", expect.any(Function));
    await settle();

    controller.dispose();
    expect(unregisterGlobal).toHaveBeenLastCalledWith("F8");
    expect(statuses.at(-1)).toBe("inactive");
  });

  it("releases a registration that completes after it is no longer wanted", async () => {
    let finish: () => void = () => {};
    const { handlers, transmit, unregisterGlobal, controller } = setup(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    controller.configure({ active: true, binding: CTRL_V, global: true });
    controller.configure({ active: true, binding: CTRL_V, global: false });
    expect(unregisterGlobal).not.toHaveBeenCalled();

    finish();
    await settle();
    expect(unregisterGlobal).toHaveBeenCalledWith("Control+KeyV");
    // Its late events no longer reach the gate.
    handlers.get("Control+KeyV")?.("pressed");
    expect(transmit).not.toHaveBeenCalled();
  });

  it("keeps a newer registration of the same key when an older one completes late", async () => {
    const pending: (() => void)[] = [];
    const { handlers, transmit, statuses, unregisterGlobal, controller } = setup(
      () =>
        new Promise<void>((resolve) => {
          pending.push(resolve);
        }),
    );
    controller.configure({ active: true, binding: CTRL_V, global: true });
    controller.configure({ active: false, binding: CTRL_V, global: true });
    controller.configure({ active: true, binding: CTRL_V, global: true });
    expect(pending).toHaveLength(2);

    // The first registration completes after the second one was asked for.
    pending[0]?.();
    await settle();
    expect(unregisterGlobal).not.toHaveBeenCalled();

    pending[1]?.();
    await settle();
    expect(statuses.at(-1)).toBe("registered");
    handlers.get("Control+KeyV")?.("pressed");
    expect(transmit).toHaveBeenLastCalledWith(true);
  });
});

describe("push to talk from the phone's button", () => {
  it("holds the gate while the button is held, alongside the key, and only while active", () => {
    const { host, transmit, controller } = setup();
    controller.screen(true);
    expect(transmit).not.toHaveBeenCalled();

    controller.configure({ active: true, binding: CTRL_V, global: false });
    controller.screen(true);
    host.fire("keydown", { code: "KeyV", ctrlKey: true });
    controller.screen(false);
    expect(transmit.mock.calls).toEqual([[true]]);
    host.fire("keyup", { code: "KeyV" });
    expect(transmit.mock.calls).toEqual([[true], [false]]);
  });

  it("lets the button go when the window loses focus", () => {
    const { host, transmit, controller } = setup();
    controller.configure({ active: true, binding: CTRL_V, global: false });
    controller.screen(true);
    host.fire("blur");
    controller.screen(false);
    expect(transmit.mock.calls).toEqual([[true], [false]]);
  });
});

it("releases touch transmission on cancel/background and disposal without a stuck hold", () => {
  const { host, transmit, controller } = setup();
  controller.configure({ active: true, binding: CTRL_V, global: false });
  controller.screen(true); controller.screen(false); controller.screen(false);
  controller.screen(true); host.fire("blur"); controller.screen(false);
  controller.screen(true); controller.dispose();
  expect(transmit.mock.calls).toEqual([[true], [false], [true], [false], [true], [false]]);
});
