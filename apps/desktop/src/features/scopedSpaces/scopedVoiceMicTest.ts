// The microphone test's controller (test round 1, T27): opened when the voice
// settings appear, closed when they go. Opening listens to the backend's two
// events -- the input level and the test's status -- and only then turns the
// test on, so no early event is missed; closing stops listening and turns the
// test off. Hearing oneself is a second ask of the same command.
//
// Commands run one after the other, in the order they were asked: the backend
// answers each on a task of its own, so a close and a reopen sent together
// could otherwise finish in the other order and leave the test off under
// settings that are open. A session ends at `close`; whatever its commands
// answer afterwards is dropped, and the status a newer event already set is
// never overwritten by an older answer (`applyStatus`).
//
// A refusal of the command shows as `errorCode`; a device that does not open
// or stops is the status's own `error`, and asking again -- `refresh` --
// tries it once more.

import {
  listenForScopedVoiceLevel,
  listenForScopedVoiceMicTest,
  scopedVoiceMicTest,
  type ScopedVoiceLevel,
  type ScopedVoiceMicTest,
} from "../../bridge/scopedVoiceBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import { scopedVoiceMicTestStore, type ScopedVoiceMicTestStore } from "./scopedVoiceMicTestStore";
import { nextScopedVoiceGeneration } from "./scopedVoiceStore";

export interface ScopedVoiceMicTestDependencies {
  store: ScopedVoiceMicTestStore;
  micTest(active: boolean, hearing: boolean): Promise<ScopedVoiceMicTest>;
  listenLevel(onLevel: (level: ScopedVoiceLevel) => void): Promise<() => void>;
  listenStatus(onStatus: (status: ScopedVoiceMicTest) => void): Promise<() => void>;
}

export interface ScopedVoiceMicTestController {
  /** The settings are open: listen, and turn the test on. */
  open(): Promise<void>;
  /**
   * Plays the processed microphone on the speaker, or stops; asking again after a failure
   * retries the devices.
   */
  refresh(hearing: boolean): Promise<void>;
  /** The settings are gone: stop listening and turn the test off. */
  close(): void;
}

const productionDependencies: ScopedVoiceMicTestDependencies = {
  store: scopedVoiceMicTestStore,
  micTest: (active, hearing) => scopedVoiceMicTest(active, hearing),
  listenLevel: (onLevel) => listenForScopedVoiceLevel(onLevel),
  listenStatus: (onStatus) => listenForScopedVoiceMicTest(onStatus),
};

export function createScopedVoiceMicTest(
  dependencies: ScopedVoiceMicTestDependencies = productionDependencies,
): ScopedVoiceMicTestController {
  const { store } = dependencies;
  let session = 0;
  let unlisteners: (() => void)[] = [];
  let queue: Promise<void> = Promise.resolve();

  /** Runs `job` once every command asked before it has finished. */
  function enqueue(job: () => Promise<void>): Promise<void> {
    const run = queue.then(job);
    queue = run.catch(() => {});
    return run;
  }

  async function ask(mine: number, hearing: boolean): Promise<void> {
    if (session !== mine) return;
    store.getState().begin();
    const generation = nextScopedVoiceGeneration();
    try {
      const status = await dependencies.micTest(true, hearing);
      if (session !== mine) return;
      store.getState().applyStatus(generation, status);
      store.getState().finish(null);
    } catch (error) {
      if (session !== mine) return;
      store.getState().finish(commandErrorCode(error));
    }
  }

  function stopListening() {
    for (const unlisten of unlisteners) unlisten();
    unlisteners = [];
  }

  async function open(): Promise<void> {
    session += 1;
    const mine = session;
    stopListening();
    store.getState().reset();
    store.getState().begin();
    const listening = await Promise.allSettled([
      dependencies.listenLevel((level) => {
        if (session === mine) store.getState().setLevel(level);
      }),
      dependencies.listenStatus((status) => {
        if (session === mine) store.getState().applyStatus(nextScopedVoiceGeneration(), status);
      }),
    ]);
    const listeners = listening.flatMap((result) =>
      result.status === "fulfilled" ? [result.value] : [],
    );
    if (session !== mine) {
      for (const unlisten of listeners) unlisten();
      return;
    }
    unlisteners = listeners;
    await enqueue(() => ask(mine, false));
  }

  function refresh(hearing: boolean): Promise<void> {
    const mine = session;
    return enqueue(() => ask(mine, hearing));
  }

  function close(): void {
    session += 1;
    stopListening();
    store.getState().reset();
    void enqueue(async () => {
      try {
        await dependencies.micTest(false, false);
      } catch {
        // Nothing listens any more; the backend stops the test with the app.
      }
    });
  }

  return { open, refresh, close };
}

export const scopedVoiceMicTestController = createScopedVoiceMicTest();
