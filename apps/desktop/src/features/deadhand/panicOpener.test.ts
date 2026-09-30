import { describe, expect, it, vi } from "vitest";

import { createPanicOpener, type PanicOpenerDeps } from "./panicOpener";
import { createPanicStore } from "./panicStore";

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function setup(overrides: Partial<PanicOpenerDeps> = {}, hidden = false) {
  const store = createPanicStore();
  let armed = true;
  const deps: PanicOpenerDeps = {
    store,
    armed: () => armed,
    summon: vi.fn(async () => hidden),
    hide: vi.fn(async () => undefined),
    ...overrides,
  };
  return { opener: createPanicOpener(deps), deps, store, disarm: () => (armed = false) };
}

describe("a press of the panic shortcut", () => {
  it("brings the window back and opens the prompt", async () => {
    const { opener, deps, store } = setup();
    await opener.request();
    expect(deps.summon).toHaveBeenCalledTimes(1);
    expect(store.getState().open).toBe(true);
  });

  it("opens nothing while the trigger is off", async () => {
    const { opener, deps, store, disarm } = setup();
    disarm();
    await opener.request();
    expect(deps.summon).not.toHaveBeenCalled();
    expect(store.getState().open).toBe(false);
  });

  it("does nothing on a second press while the window is coming back or the prompt is up", async () => {
    const back = deferred<boolean>();
    const { opener, deps, store } = setup({ summon: vi.fn(() => back.promise) });
    const first = opener.request();
    await opener.request();
    expect(deps.summon).toHaveBeenCalledTimes(1);
    back.resolve(false);
    await first;
    expect(store.getState().open).toBe(true);
    await opener.request();
    expect(deps.summon).toHaveBeenCalledTimes(1);
  });

  it("opens no prompt, and sends a hidden window back, when the trigger went off meanwhile", async () => {
    const back = deferred<boolean>();
    const { opener, deps, store, disarm } = setup({ summon: vi.fn(() => back.promise) });
    const press = opener.request();
    disarm();
    back.resolve(true);
    await press;
    expect(store.getState().open).toBe(false);
    expect(deps.hide).toHaveBeenCalledTimes(1);
  });

  it("leaves a window that was showing alone when that trigger went off meanwhile", async () => {
    const back = deferred<boolean>();
    const { opener, deps, disarm } = setup({ summon: vi.fn(() => back.promise) });
    const press = opener.request();
    disarm();
    back.resolve(false);
    await press;
    expect(deps.hide).not.toHaveBeenCalled();
  });
});

describe("the end of the prompt without a wipe", () => {
  it("sends a window that sat in the tray back there", async () => {
    const { opener, deps, store } = setup({}, true);
    await opener.request();
    opener.close();
    expect(store.getState().open).toBe(false);
    expect(deps.hide).toHaveBeenCalledTimes(1);
    // Once: a second close finds the prompt gone.
    opener.close();
    expect(deps.hide).toHaveBeenCalledTimes(1);
  });

  it("leaves a window that was showing where it is", async () => {
    const { opener, deps, store } = setup({}, false);
    await opener.request();
    opener.close();
    expect(store.getState().open).toBe(false);
    expect(deps.hide).not.toHaveBeenCalled();
  });

  it("forgets where the window was: the next press asks again", async () => {
    let hidden = true;
    const { opener, deps } = setup({ summon: vi.fn(async () => hidden) });
    await opener.request();
    opener.close();
    hidden = false;
    await opener.request();
    opener.close();
    expect(deps.hide).toHaveBeenCalledTimes(1);
  });

  it("does nothing when no prompt is up", () => {
    const { opener, deps } = setup();
    opener.close();
    expect(deps.hide).not.toHaveBeenCalled();
  });
});
