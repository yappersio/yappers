// One jump from a reply's quoted line to the message it answers, apart from React (test round 1,
// T20). A press starts the jump; a press while one runs, or while the quote is off the screen,
// does nothing (one at a time); when it ends, the notice its outcome calls for is delivered, with
// a way to go on when there is one; and a jump that ends after the quote left the screen
// (`attach`'s stop) says nothing. A jump that throws counts as failed.

import { createStore, type StoreApi } from "zustand/vanilla";

/** What a jump that did not land tells the reader. */
export type JumpNotice =
  /** The message is further back than one attempt reads: offer to keep loading. */
  | { kind: "further" }
  /** The message is no longer there. */
  | { kind: "missing" }
  | { kind: "failed" };

export interface JumpRunnerState {
  /** A jump is under way. */
  busy: boolean;
}

export interface JumpRunnerDependencies {
  /** Runs the jump: the notice its outcome calls for, or null when it landed (or was overtaken). */
  run(): Promise<JumpNotice | null>;
  /** Shows a notice; `again` runs the jump once more. */
  deliver(notice: JumpNotice, again: () => void): void;
}

export interface JumpRunner {
  store: StoreApi<JumpRunnerState>;
  press(): void;
  /** The quote is on screen; returns the stop for when it leaves. */
  attach(): () => void;
}

export function createJumpRunner(dependencies: JumpRunnerDependencies): JumpRunner {
  const store = createStore<JumpRunnerState>()(() => ({ busy: false }));
  let attaching = 0;
  let live = false;
  let running = false;

  async function press(): Promise<void> {
    if (running || !live) return;
    running = true;
    const mine = attaching;
    store.setState({ busy: true });
    const notice = await dependencies.run().catch((): JumpNotice => ({ kind: "failed" }));
    running = false;
    if (mine !== attaching || !live) return;
    store.setState({ busy: false });
    if (notice !== null) dependencies.deliver(notice, () => void press());
  }

  return {
    store,
    press: () => void press(),
    attach() {
      attaching += 1;
      const mine = attaching;
      live = true;
      return () => {
        if (mine !== attaching) return;
        live = false;
        store.setState({ busy: false });
      };
    },
  };
}
