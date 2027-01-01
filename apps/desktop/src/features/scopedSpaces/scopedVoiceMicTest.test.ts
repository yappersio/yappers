import { describe, expect, it, vi } from "vitest";

import type { ScopedVoiceLevel, ScopedVoiceMicTest } from "../../bridge/scopedVoiceBridge";

import { createScopedVoiceMicTest } from "./scopedVoiceMicTest";
import {
  createScopedVoiceMicTestStore,
  MIC_TEST_OFF,
  NO_MIC_LEVEL,
} from "./scopedVoiceMicTestStore";

const listening: ScopedVoiceMicTest = {
  active: true,
  hearing: false,
  source: "device",
  error: null,
};
const hearingSelf: ScopedVoiceMicTest = { ...listening, hearing: true };
const inCall: ScopedVoiceMicTest = { active: true, hearing: false, source: "call", error: null };

/** A promise the test settles by hand. */
function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<Value>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Lets every settled promise run its continuations. */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function harness() {
  const store = createScopedVoiceMicTestStore();
  const order: string[] = [];
  const asks: Array<{ active: boolean; hearing: boolean }> = [];
  let answers: Array<ReturnType<typeof deferred<ScopedVoiceMicTest>>> = [];
  let onLevel: (level: ScopedVoiceLevel) => void = () => {};
  let onStatus: (status: ScopedVoiceMicTest) => void = () => {};
  const unlistenLevel = vi.fn(() => order.push("unlisten-level"));
  const unlistenStatus = vi.fn(() => order.push("unlisten-status"));
  const controller = createScopedVoiceMicTest({
    store,
    micTest: (active, hearing) => {
      order.push(`ask:${active}:${hearing}`);
      asks.push({ active, hearing });
      const answer = deferred<ScopedVoiceMicTest>();
      answers.push(answer);
      return answer.promise;
    },
    listenLevel: (handler) => {
      order.push("listen-level");
      onLevel = handler;
      return Promise.resolve(unlistenLevel);
    },
    listenStatus: (handler) => {
      order.push("listen-status");
      onStatus = handler;
      return Promise.resolve(unlistenStatus);
    },
  });
  return {
    store,
    controller,
    order,
    asks,
    /** The `index`-th command asked, to answer. */
    answer: (index: number) => {
      const answer = answers[index];
      if (answer === undefined) throw new Error(`command ${index} was never asked`);
      return answer;
    },
    level: (level: ScopedVoiceLevel) => onLevel(level),
    status: (status: ScopedVoiceMicTest) => onStatus(status),
    unlistenLevel,
    unlistenStatus,
  };
}

describe("the microphone test controller", () => {
  it("listens to both events before it turns the test on, so no early event is missed", async () => {
    const { controller, order, answer, store } = harness();
    const opening = controller.open();
    await flush();
    expect(order).toEqual(["listen-level", "listen-status", "ask:true:false"]);
    expect(store.getState().pending).toBe(true);

    answer(0).resolve(listening);
    await opening;
    expect(store.getState().status).toEqual(listening);
    expect(store.getState().pending).toBe(false);
    expect(store.getState().errorCode).toBeNull();
  });

  it("shows the levels the backend reports while the test runs", async () => {
    const { controller, answer, store, level } = harness();
    const opening = controller.open();
    await flush();
    answer(0).resolve(listening);
    await opening;

    level({ level: 0.4, open: true });
    expect(store.getState().level).toEqual({ level: 0.4, open: true });
    level({ level: 0.05, open: false });
    expect(store.getState().level).toEqual({ level: 0.05, open: false });
  });

  it("drops a level that arrives after the test was turned off, and forgets the level", async () => {
    const { controller, answer, store, level, status } = harness();
    const opening = controller.open();
    await flush();
    answer(0).resolve(listening);
    await opening;
    level({ level: 0.6, open: true });

    status(MIC_TEST_OFF);
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);
    level({ level: 0.9, open: true });
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);
  });

  it("follows the status events, and never lets an older answer overwrite a newer event", async () => {
    const { controller, answer, store, status } = harness();
    const opening = controller.open();
    await flush();

    // The event about hearing arrives before the answer to the command that began the test.
    status(hearingSelf);
    answer(0).resolve(listening);
    await opening;
    expect(store.getState().status).toEqual(hearingSelf);

    status(inCall);
    expect(store.getState().status).toEqual(inCall);
  });

  it("asks for hearing oneself, and asking again after a failure is how the devices are retried", async () => {
    const { controller, answer, store, asks } = harness();
    const opening = controller.open();
    await flush();
    const failed: ScopedVoiceMicTest = { ...listening, error: "device_busy" };
    answer(0).resolve(failed);
    await opening;
    expect(store.getState().status.error).toBe("device_busy");

    const retrying = controller.refresh(true);
    await flush();
    expect(asks.at(-1)).toEqual({ active: true, hearing: true });
    answer(1).resolve(hearingSelf);
    await retrying;
    expect(store.getState().status).toEqual(hearingSelf);
    expect(store.getState().status.error).toBeNull();
  });

  it("runs commands one after the other, in the order they were asked", async () => {
    const { controller, answer, asks } = harness();
    const opening = controller.open();
    await flush();
    const hearing = controller.refresh(true);
    const quiet = controller.refresh(false);
    await flush();
    // Nothing else is asked while the first command has not answered.
    expect(asks).toEqual([{ active: true, hearing: false }]);

    answer(0).resolve(listening);
    await opening;
    await flush();
    expect(asks).toHaveLength(2);
    expect(asks[1]).toEqual({ active: true, hearing: true });
    answer(1).resolve(hearingSelf);
    await hearing;
    await flush();
    expect(asks[2]).toEqual({ active: true, hearing: false });
    answer(2).resolve(listening);
    await quiet;
  });

  it("shows a refused command's code, and the next command clears it", async () => {
    const { controller, answer, store } = harness();
    const opening = controller.open();
    await flush();
    answer(0).reject({ code: "scoped_storage_unavailable" });
    await opening;
    expect(store.getState().errorCode).toBe("scoped_storage_unavailable");
    expect(store.getState().pending).toBe(false);

    const again = controller.refresh(false);
    await flush();
    expect(store.getState().errorCode).toBeNull();
    answer(1).resolve(listening);
    await again;
    expect(store.getState().status).toEqual(listening);
  });

  it("stops listening and turns the test off on close, after the command in flight", async () => {
    const { controller, answer, store, order, asks } = harness();
    const opening = controller.open();
    await flush();
    controller.close();
    expect(order.filter((entry) => entry.startsWith("unlisten"))).toEqual([
      "unlisten-level",
      "unlisten-status",
    ]);
    expect(store.getState().status).toEqual(MIC_TEST_OFF);

    // The answer of the command that began the test belongs to a session that has ended.
    answer(0).resolve(listening);
    await opening;
    expect(store.getState().status).toEqual(MIC_TEST_OFF);
    expect(store.getState().pending).toBe(false);
    await flush();
    expect(asks).toEqual([
      { active: true, hearing: false },
      { active: false, hearing: false },
    ]);
  });

  it("ends a close whose off command failed without leaving a mark", async () => {
    const { controller, answer, store } = harness();
    const opening = controller.open();
    await flush();
    answer(0).resolve(listening);
    await opening;

    controller.close();
    await flush();
    answer(1).reject({ code: "backend_unavailable" });
    await flush();
    expect(store.getState().errorCode).toBeNull();
    expect(store.getState().status).toEqual(MIC_TEST_OFF);
  });

  it("orders a close and a reopen so the test ends on, never off", async () => {
    const { controller, answer, asks, store } = harness();
    const first = controller.open();
    await flush();
    answer(0).resolve(listening);
    await first;

    controller.close();
    const second = controller.open();
    await flush();
    // The off command goes first; the new session's start waits behind it.
    expect(asks).toEqual([
      { active: true, hearing: false },
      { active: false, hearing: false },
    ]);
    answer(1).resolve(MIC_TEST_OFF);
    await flush();
    expect(asks).toHaveLength(3);
    expect(asks[2]).toEqual({ active: true, hearing: false });
    answer(2).resolve(listening);
    await second;
    expect(store.getState().status).toEqual(listening);
  });

  it("resumes listening without hearing oneself after a cover closes", async () => {
    const micTest = vi.fn().mockResolvedValue(listening);
    const controller = createScopedVoiceMicTest({
      store: createScopedVoiceMicTestStore(),
      micTest,
      listenLevel: () => Promise.resolve(() => {}),
      listenStatus: () => Promise.resolve(() => {}),
    });
    await controller.open();
    await controller.refresh(true);
    controller.close();
    await controller.open();
    expect(micTest.mock.calls).toEqual([[true, false], [true, true], [false, false], [true, false]]);
    controller.close();
  });

  it("ignores events of a session that has ended", async () => {
    const { controller, answer, store, status, level } = harness();
    const opening = controller.open();
    await flush();
    answer(0).resolve(listening);
    await opening;
    controller.close();

    status(hearingSelf);
    level({ level: 0.7, open: true });
    expect(store.getState().status).toEqual(MIC_TEST_OFF);
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);
  });

  it("gives up a listener that only stood after its session ended", async () => {
    const store = createScopedVoiceMicTestStore();
    const late = deferred<() => void>();
    const unlisten = vi.fn();
    const micTest = vi.fn().mockResolvedValue(MIC_TEST_OFF);
    const controller = createScopedVoiceMicTest({
      store,
      micTest,
      listenLevel: () => late.promise,
      listenStatus: () => Promise.resolve(() => {}),
    });
    const opening = controller.open();
    controller.close();
    late.resolve(unlisten);
    await opening;
    expect(unlisten).toHaveBeenCalledTimes(1);
    // Only the close's off command was asked: the session that never listened never began.
    await flush();
    expect(micTest.mock.calls).toEqual([[false, false]]);
  });
});
