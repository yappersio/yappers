// The deadhand wired to its real singletons (`deadhandRuntime.ts`), with only the Tauri edge faked:
// the status the backend reports reaches the store, a press of the registered shortcut brings the
// window back and opens the prompt, and the prompt's entry sends the panic command and waits for a
// wipe that never answers.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { register, unregister, type ShortcutEvent } from "@tauri-apps/plugin-global-shortcut";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setPanicWindowForTest } from "../../bridge/panicWindowBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { toast } from "../../shared/ui/overlay/toast";
import { deadhandStore } from "./deadhandStore";
import { panicEntry, panicOpener, panicRegistrar, startDeadhand } from "./deadhandRuntime";
import { panicStore } from "./panicStore";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/plugin-global-shortcut", () => ({ register: vi.fn(), unregister: vi.fn() }));

const ARMED = {
  available: true,
  panicShortcut: "Control+Alt+KeyP",
  duressSet: false,
  inactivityDays: null,
  lastUnlockedAtMs: null,
  wipeDueAtMs: null,
  recoveryWordsAvailable: true,
  seq: 4,
};

function reset() {
  deadhandStore.setState({ status: null, unreadable: false, shortcut: "off" });
  panicStore.getState().hide();
  panicEntry.clearProblem();
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  vi.mocked(register).mockReset();
  vi.mocked(unregister).mockReset();
  vi.mocked(listen).mockResolvedValue(() => undefined);
  vi.mocked(register).mockResolvedValue(undefined);
  vi.mocked(unregister).mockResolvedValue(undefined);
  setPanicWindowForTest(null);
  reset();
});

/** Lets the promises the runtime started settle. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("following the backend's deadhand", () => {
  it("reads the status at the start into the store, and hears each change after", async () => {
    vi.mocked(invoke).mockResolvedValue(ARMED);
    const stop = startDeadhand();
    await settle();
    expect(deadhandStore.getState().status).toEqual(ARMED);
    const handler = vi.mocked(listen).mock.calls[0]?.[1] as (event: { payload: unknown }) => void;
    handler({ payload: { ...ARMED, panicShortcut: null, seq: 5 } });
    expect(deadhandStore.getState().status?.panicShortcut).toBeNull();
    // An older event never undoes a newer one.
    handler({ payload: ARMED });
    expect(deadhandStore.getState().status?.seq).toBe(5);
    stop();
  });

  it("calls the status unreadable when the read fails and none is held", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    const stop = startDeadhand();
    await settle();
    expect(deadhandStore.getState().unreadable).toBe(true);
    expect(deadhandStore.getState().status).toBeNull();
    stop();
  });

  it("recovers the panic shortcut from the status emitted after an unlock", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    const stop = startDeadhand();
    await settle();
    expect(deadhandStore.getState().unreadable).toBe(true);
    const handler = vi.mocked(listen).mock.calls[0]?.[1] as (event: { payload: unknown }) => void;
    handler({ payload: ARMED });
    expect(deadhandStore.getState().unreadable).toBe(false);
    panicRegistrar.sync(deadhandStore.getState().status?.panicShortcut ?? null);
    await panicRegistrar.settled();
    expect(register).toHaveBeenCalledWith(ARMED.panicShortcut, expect.any(Function));
    expect(deadhandStore.getState().shortcut).toBe("registered");
    panicRegistrar.sync(null);
    await panicRegistrar.settled();
    stop();
  });
});

describe("a press of the panic shortcut", () => {
  it("brings the window back and opens the prompt, from the status to the screen", async () => {
    setPanicWindowForTest(() => ({ isVisible: async () => true, close: async () => undefined }));
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "summon_main_window") return null;
      throw new Error(`unexpected ${command}`);
    });
    deadhandStore.getState().apply(ARMED);
    panicRegistrar.sync(ARMED.panicShortcut);
    await panicRegistrar.settled();
    expect(register).toHaveBeenCalledWith("Control+Alt+KeyP", expect.any(Function));
    expect(deadhandStore.getState().shortcut).toBe("registered");

    const handler = vi.mocked(register).mock.calls[0]?.[1] as (event: ShortcutEvent) => void;
    handler({ shortcut: "Control+Alt+KeyP", id: 1, state: "Released" });
    await settle();
    expect(panicStore.getState().open).toBe(false);
    handler({ shortcut: "Control+Alt+KeyP", id: 1, state: "Pressed" });
    await settle();
    expect(invoke).toHaveBeenCalledWith("summon_main_window");
    expect(panicStore.getState().open).toBe(true);
    panicOpener.close();
    expect(panicStore.getState().open).toBe(false);
    panicRegistrar.sync(null);
    await panicRegistrar.settled();
  });

  it("opens no prompt once the trigger is off", async () => {
    deadhandStore.getState().apply({ ...ARMED, panicShortcut: null });
    await panicOpener.request();
    expect(panicStore.getState().open).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("opens no prompt without an app password, even if a shortcut is still named", async () => {
    deadhandStore.getState().apply({ ...ARMED, available: false, seq: 6 });
    await panicOpener.request();
    expect(panicStore.getState().open).toBe(false);
  });
});

describe("the trigger going off under an open prompt", () => {
  /** Starts following the backend and returns the handler that delivers its status events. */
  async function following() {
    vi.mocked(invoke).mockResolvedValue(ARMED);
    const stop = startDeadhand();
    await settle();
    const handler = vi.mocked(listen).mock.calls[0]?.[1] as (event: { payload: unknown }) => void;
    return { stop, handler };
  }

  it("closes the prompt and says nothing was wiped, when another window turned the trigger off", async () => {
    const show = vi.spyOn(toast, "show").mockReturnValue("toast-1");
    const { stop, handler } = await following();
    panicStore.getState().show();

    handler({ payload: { ...ARMED, panicShortcut: null, seq: 5 } });

    expect(panicStore.getState().open).toBe(false);
    expect(show).toHaveBeenCalledTimes(1);
    expect(show).toHaveBeenCalledWith({ tone: "info", title: enCatalog.deadhand.panic.turnedOff });
    stop();
    show.mockRestore();
  });

  it("closes it too when the app password that guards the trigger was removed", async () => {
    const show = vi.spyOn(toast, "show").mockReturnValue("toast-1");
    const { stop, handler } = await following();
    panicStore.getState().show();

    // Removing the app password turns every trigger off and makes the settings unavailable.
    handler({ payload: { ...ARMED, available: false, panicShortcut: null, seq: 5 } });

    expect(panicStore.getState().open).toBe(false);
    expect(show).toHaveBeenCalledTimes(1);
    stop();
    show.mockRestore();
  });

  it("sends a window that sat in the tray back there when the prompt goes", async () => {
    const show = vi.spyOn(toast, "show").mockReturnValue("toast-1");
    const close = vi.fn(async () => undefined);
    setPanicWindowForTest(() => ({ isVisible: async () => false, close }));
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "summon_main_window" ? null : ARMED,
    );
    const stop = startDeadhand();
    await settle();
    const handler = vi.mocked(listen).mock.calls[0]?.[1] as (event: { payload: unknown }) => void;
    await panicOpener.request();
    expect(panicStore.getState().open).toBe(true);

    handler({ payload: { ...ARMED, panicShortcut: null, seq: 5 } });

    expect(panicStore.getState().open).toBe(false);
    expect(close).toHaveBeenCalledTimes(1);
    stop();
    show.mockRestore();
  });

  it("leaves the prompt alone for every other change while the trigger stays on", async () => {
    const show = vi.spyOn(toast, "show").mockReturnValue("toast-1");
    const { stop, handler } = await following();
    panicStore.getState().show();

    handler({ payload: { ...ARMED, duressSet: true, seq: 5 } });
    handler({ payload: { ...ARMED, panicShortcut: "Control+Alt+KeyK", seq: 6 } });
    deadhandStore.getState().setShortcut("registered");

    expect(panicStore.getState().open).toBe(true);
    expect(show).not.toHaveBeenCalled();
    stop();
    show.mockRestore();
  });

  it("says nothing when no prompt was open, and stops watching once stopped", async () => {
    const show = vi.spyOn(toast, "show").mockReturnValue("toast-1");
    const { stop, handler } = await following();

    handler({ payload: { ...ARMED, panicShortcut: null, seq: 5 } });
    expect(show).not.toHaveBeenCalled();

    stop();
    panicStore.getState().show();
    deadhandStore.getState().apply({ ...ARMED, panicShortcut: null, seq: 6 });
    expect(panicStore.getState().open).toBe(true);
    expect(show).not.toHaveBeenCalled();
    show.mockRestore();
  });
});

describe("the panic prompt's entry", () => {
  beforeEach(() => panicStore.getState().show());

  it("keeps a wrong password's refusal with its wait, and sends nothing while the wait runs", async () => {
    const retryAtMs = Date.now() + 60_000;
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "deadhand_panic") throw { code: "app_password_wrong", retryAtMs };
      return null;
    });
    expect(await panicEntry.submit("nope", null)).toBe("refused");
    expect(panicEntry.getState()).toEqual({
      pending: false,
      problem: { code: "app_password_wrong", retryAtMs },
    });
    expect(await panicEntry.submit("again", null)).toBe("waiting");
    const sent = vi.mocked(invoke).mock.calls.filter(([command]) => command === "deadhand_panic");
    expect(sent).toHaveLength(1);
  });

  it("drops a refusal that arrives after the prompt was closed", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "deadhand_panic") {
        panicStore.getState().hide();
        throw { code: "app_password_wrong", retryAtMs: null };
      }
      return null;
    });
    expect(await panicEntry.submit("nope", null)).toBe("refused");
    expect(panicEntry.getState().problem).toBeNull();
  });

  // Last: a wipe never answers, so the entry stays busy for the rest of this page, as in the app.
  it("sends the panic command and, on the right password, never answers", async () => {
    vi.mocked(invoke).mockReturnValue(new Promise(() => undefined));
    let settled = false;
    void panicEntry.submit("hub-preview", null).then(() => (settled = true));
    await settle();
    expect(invoke).toHaveBeenCalledWith("deadhand_panic", { password: "hub-preview" });
    expect(panicEntry.getState().pending).toBe(true);
    expect(settled).toBe(false);
    // A second entry while the wipe runs is ignored.
    expect(await panicEntry.submit("hub-preview", null)).toBe("busy");
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
