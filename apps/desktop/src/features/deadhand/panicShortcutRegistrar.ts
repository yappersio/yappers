// Keeps the panic shortcut registered with the system (test round 1, T44): whichever accelerator the
// deadhand status names, Hub holds exactly that one system-wide, so a press reaches it while the app
// sits in the tray. Changes are applied one at a time, in order -- the old key is let go before the new
// one is taken, and a status that changes again while a registration is under way is applied after it.
// A key the system refuses (another app holds it) is reported once as `unavailable` and not retried
// until the accelerator changes or `retry` is called; it never leaves the old key registered.
//
// Everything it touches comes in through `PanicRegistrarDeps`, so the tests run it on fakes.

import type { PanicShortcutState } from "./deadhandStore";

export interface PanicRegistrarDeps {
  register(accelerator: string, onPressed: () => void): Promise<void>;
  unregister(accelerator: string): Promise<void>;
  /** A press of the registered shortcut. */
  onPressed(): void;
  report(state: PanicShortcutState): void;
}

export interface PanicRegistrar {
  /** Makes `accelerator` (or none, with `null`) the one shortcut Hub holds. */
  sync(accelerator: string | null): void;
  /** Tries again for an accelerator the system refused. */
  retry(): void;
  /** Resolves once every change asked for so far is applied. */
  settled(): Promise<void>;
}

export function createPanicRegistrar(deps: PanicRegistrarDeps): PanicRegistrar {
  let wanted: string | null = null;
  let held: string | null = null;
  /** The accelerator the system refused; not tried again until something changes. */
  let refused: string | null = null;
  let running: Promise<void> | null = null;
  let dirty = false;

  async function apply(): Promise<void> {
    for (;;) {
      if (held !== null && held !== wanted) {
        const old = held;
        held = null;
        await deps.unregister(old).catch(() => undefined);
        continue;
      }
      if (wanted === null) {
        refused = null;
        deps.report("off");
        return;
      }
      if (held === wanted) {
        deps.report("registered");
        return;
      }
      if (refused === wanted) {
        deps.report("unavailable");
        return;
      }
      deps.report("starting");
      const target = wanted;
      try {
        await deps.register(target, deps.onPressed);
        held = target;
      } catch {
        refused = target;
      }
    }
  }

  function kick(): void {
    if (running !== null) {
      dirty = true;
      return;
    }
    running = (async () => {
      do {
        dirty = false;
        await apply();
      } while (dirty);
    })().finally(() => {
      running = null;
    });
  }

  return {
    sync(accelerator) {
      if (accelerator === wanted) return;
      wanted = accelerator;
      kick();
    },
    retry() {
      refused = null;
      kick();
    },
    settled: async () => {
      while (running !== null) await running;
    },
  };
}
