import { describe, expect, it, vi } from "vitest";

import type { PanicShortcutState } from "./deadhandStore";
import { createPanicRegistrar, type PanicRegistrarDeps } from "./panicShortcutRegistrar";

/** A promise a test settles by hand. */
function deferred<T = void>() {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function setup(overrides: Partial<PanicRegistrarDeps> = {}) {
  const calls: string[] = [];
  const reports: PanicShortcutState[] = [];
  const deps: PanicRegistrarDeps = {
    register: vi.fn(async (accelerator: string) => {
      calls.push(`register ${accelerator}`);
    }),
    unregister: vi.fn(async (accelerator: string) => {
      calls.push(`unregister ${accelerator}`);
    }),
    onPressed: vi.fn(),
    report: (state) => reports.push(state),
    ...overrides,
  };
  return { registrar: createPanicRegistrar(deps), deps, calls, reports };
}

describe("holding the panic shortcut", () => {
  it("registers the accelerator the status names and says it is registered", async () => {
    const { registrar, deps, calls, reports } = setup();
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    expect(calls).toEqual(["register Control+Alt+KeyP"]);
    expect(reports).toEqual(["starting", "registered"]);
    // A press reaches the handler the registration was given.
    const handler = vi.mocked(deps.register).mock.calls[0]?.[1];
    handler?.();
    expect(deps.onPressed).toHaveBeenCalledTimes(1);
  });

  it("does nothing again for the accelerator it holds", async () => {
    const { registrar, calls } = setup();
    registrar.sync("Control+Alt+KeyP");
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    expect(calls).toEqual(["register Control+Alt+KeyP"]);
  });

  it("lets the old key go before it takes the new one", async () => {
    const { registrar, calls, reports } = setup();
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    registrar.sync("Control+Alt+KeyO");
    await registrar.settled();
    expect(calls).toEqual([
      "register Control+Alt+KeyP",
      "unregister Control+Alt+KeyP",
      "register Control+Alt+KeyO",
    ]);
    expect(reports.at(-1)).toBe("registered");
  });

  it("lets go of the key when the trigger goes off", async () => {
    const { registrar, calls, reports } = setup();
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    registrar.sync(null);
    await registrar.settled();
    expect(calls).toEqual(["register Control+Alt+KeyP", "unregister Control+Alt+KeyP"]);
    expect(reports.at(-1)).toBe("off");
  });

  it("applies a change that comes while a registration is under way after it, in order", async () => {
    const taking = deferred();
    const register = vi.fn((accelerator: string) => {
      order.push(`register ${accelerator}`);
      return order.length === 1 ? taking.promise : Promise.resolve();
    });
    const order: string[] = [];
    const { registrar } = setup({
      register,
      unregister: vi.fn(async (accelerator: string) => {
        order.push(`unregister ${accelerator}`);
      }),
    });
    registrar.sync("Control+Alt+KeyP");
    registrar.sync("Control+Alt+KeyO");
    registrar.sync(null);
    expect(order).toEqual(["register Control+Alt+KeyP"]);
    taking.resolve();
    await registrar.settled();
    // The first key is taken, then let go; the second was never wanted at the end.
    expect(order).toEqual(["register Control+Alt+KeyP", "unregister Control+Alt+KeyP"]);
  });

  it("reports a key the system refuses once, and does not try again until told to", async () => {
    let refuse = true;
    const { registrar, deps, reports } = setup({
      register: vi.fn(async () => {
        if (refuse) throw new Error("already registered by another application");
      }),
    });
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    expect(reports).toEqual(["starting", "unavailable"]);
    expect(deps.register).toHaveBeenCalledTimes(1);
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    expect(deps.register).toHaveBeenCalledTimes(1);
    refuse = false;
    registrar.retry();
    await registrar.settled();
    expect(deps.register).toHaveBeenCalledTimes(2);
    expect(reports.at(-1)).toBe("registered");
  });

  it("takes another key after one was refused, and forgets the refusal when the trigger goes off", async () => {
    const { registrar, deps, reports } = setup({
      register: vi.fn(async (accelerator: string) => {
        if (accelerator === "Control+Alt+KeyP") throw new Error("taken");
      }),
    });
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    registrar.sync("Control+Alt+KeyO");
    await registrar.settled();
    expect(reports.at(-1)).toBe("registered");
    registrar.sync(null);
    await registrar.settled();
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    // The refused key is tried afresh after the trigger was off in between.
    expect(deps.register).toHaveBeenCalledTimes(3);
  });

  it("ignores a key that will not let go: the new one is still taken", async () => {
    const { registrar, reports } = setup({
      unregister: vi.fn(async () => {
        throw new Error("not registered");
      }),
    });
    registrar.sync("Control+Alt+KeyP");
    await registrar.settled();
    registrar.sync("Control+Alt+KeyO");
    await registrar.settled();
    expect(reports.at(-1)).toBe("registered");
  });
});
