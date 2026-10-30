import { beforeEach, describe, expect, it, vi } from "vitest";

import { dmCallLog, type DmCallLogEntry } from "../../../bridge/dmCallsBridge";

import {
  createDmCallLogStore,
  loadDmCallLog,
  mergeCallEntries,
  recordDmCallEnded,
} from "./dmCallLogStore";

vi.mock("../../../bridge/dmCallsBridge", () => ({ dmCallLog: vi.fn() }));

const PEER = "a".repeat(64);
const OTHER = "b".repeat(64);

function entry(id: string, endedAtMs: number, peer = PEER): DmCallLogEntry {
  return {
    callId: id.repeat(32).slice(0, 32),
    peerAccountId: peer,
    video: false,
    direction: "incoming",
    outcome: "missed",
    startedAtMs: endedAtMs - 1_000,
    connectedAtMs: null,
    endedAtMs,
    durationMs: 0,
  };
}

function activeStore() {
  const store = createDmCallLogStore();
  store.getState().activateAccount("acc-1");
  return store;
}

beforeEach(() => {
  vi.mocked(dmCallLog).mockReset();
});

describe("mergeCallEntries", () => {
  it("keeps one entry per call, the later one, oldest first", () => {
    const merged = mergeCallEntries(
      [entry("1", 300), entry("2", 100)],
      [entry("2", 100), entry("3", 200)],
    );
    expect(merged.map((call) => call.endedAtMs)).toEqual([100, 200, 300]);
  });

  it("orders calls that ended together by their id", () => {
    const merged = mergeCallEntries([entry("2", 100)], [entry("1", 100)]);
    expect(merged.map((call) => call.callId[0])).toEqual(["1", "2"]);
  });
});

describe("loadDmCallLog", () => {
  it("reads a friend's calls into the store", async () => {
    const store = activeStore();
    vi.mocked(dmCallLog).mockResolvedValue({ entries: [entry("1", 100), entry("2", 200)] });

    await loadDmCallLog(store, PEER);

    expect(dmCallLog).toHaveBeenCalledWith(PEER);
    expect(store.getState().peers[PEER]).toHaveLength(2);
    expect(store.getState().peers[OTHER]).toBeUndefined();
  });

  it("keeps a call that ended while the read ran, and drops nothing", async () => {
    const store = activeStore();
    let answer: (log: { entries: DmCallLogEntry[] }) => void = () => {};
    vi.mocked(dmCallLog).mockReturnValue(new Promise((resolve) => (answer = resolve)));

    const loading = loadDmCallLog(store, PEER);
    recordDmCallEnded(store, entry("9", 900));
    answer({ entries: [entry("1", 100)] });
    await loading;

    expect(store.getState().peers[PEER]?.map((call) => call.endedAtMs)).toEqual([100, 900]);
  });

  it("keeps what is held when the read fails", async () => {
    const store = activeStore();
    vi.mocked(dmCallLog).mockResolvedValueOnce({ entries: [entry("1", 100)] });
    await loadDmCallLog(store, PEER);
    vi.mocked(dmCallLog).mockRejectedValueOnce({ code: "backend_unavailable" });

    await loadDmCallLog(store, PEER);

    expect(store.getState().peers[PEER]).toHaveLength(1);
  });

  it("does nothing without an account, and lands nothing for an account that left", async () => {
    const idle = createDmCallLogStore();
    await loadDmCallLog(idle, PEER);
    expect(dmCallLog).not.toHaveBeenCalled();

    const store = activeStore();
    let answer: (log: { entries: DmCallLogEntry[] }) => void = () => {};
    vi.mocked(dmCallLog).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const loading = loadDmCallLog(store, PEER);
    store.getState().activateAccount("acc-2");
    answer({ entries: [entry("1", 100)] });
    await loading;
    expect(store.getState().peers).toEqual({});
  });
});

describe("recordDmCallEnded", () => {
  it("adds an ended call to the friend's log once that log is held", async () => {
    const store = activeStore();
    vi.mocked(dmCallLog).mockResolvedValue({ entries: [entry("1", 100)] });
    await loadDmCallLog(store, PEER);

    recordDmCallEnded(store, entry("2", 200));
    recordDmCallEnded(store, entry("2", 200));

    expect(store.getState().peers[PEER]).toHaveLength(2);
  });

  it("leaves a friend whose conversation was never opened to the read", () => {
    const store = activeStore();
    recordDmCallEnded(store, entry("2", 200, OTHER));
    expect(store.getState().peers).toEqual({});
  });
});
