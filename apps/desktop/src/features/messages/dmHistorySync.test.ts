import { describe, expect, it } from "vitest";

import type {
  DmHistoryPeerSyncStatus,
  DmHistorySyncStatus,
} from "../../bridge/dmHistorySyncBridge";

import { dmHistorySyncView } from "./dmHistorySync";

const ACCOUNT = "a".repeat(64);

function peer(overrides: Partial<DmHistoryPeerSyncStatus> = {}): DmHistoryPeerSyncStatus {
  return {
    deviceId: "d".repeat(64),
    deviceGeneration: 1,
    cursor: "0",
    head: "0",
    syncing: false,
    error: null,
    ...overrides,
  };
}

function status(
  peers: DmHistoryPeerSyncStatus[],
  overrides: Partial<DmHistorySyncStatus> = {},
): DmHistorySyncStatus {
  return { accountId: ACCOUNT, sessionId: 1, running: true, peers, routeError: null, ...overrides };
}

describe("the DM history sync a conversation shows", () => {
  it("shows nothing before the first answer, while no network runs, or for another account", () => {
    expect(dmHistorySyncView(null, ACCOUNT)).toBeNull();
    expect(dmHistorySyncView(status([], { running: false }), ACCOUNT)).toBeNull();
    expect(dmHistorySyncView(status([peer({ cursor: "1", head: "9" })], { accountId: null }), ACCOUNT)).toBeNull();
    expect(dmHistorySyncView(status([peer({ cursor: "1", head: "9" })]), "b".repeat(64))).toBeNull();
  });

  it("shows nothing when every log is pulled, however many brief runs a new message sets off", () => {
    expect(dmHistorySyncView(status([]), ACCOUNT)).toBeNull();
    expect(dmHistorySyncView(status([peer()]), ACCOUNT)).toBeNull();
    expect(dmHistorySyncView(status([peer({ cursor: "40", head: "40", syncing: true })]), ACCOUNT)).toBeNull();
  });

  it("shows nothing for a device that has not answered yet", () => {
    expect(dmHistorySyncView(status([peer({ syncing: true })]), ACCOUNT)).toBeNull();
  });

  it("shows how far a pull has come while a log is still short of its head", () => {
    expect(dmHistorySyncView(status([peer({ cursor: "25", head: "100", syncing: true })]), ACCOUNT)).toEqual({ percent: 25 });
    // Between two runs of the same pull nothing is in flight, and it is still the same sync.
    expect(dmHistorySyncView(status([peer({ cursor: "25", head: "100" })]), ACCOUNT)).toEqual({ percent: 25 });
  });

  it("never reads a pull that is not done as done, nor a finished one as short", () => {
    expect(dmHistorySyncView(status([peer({ cursor: "999", head: "1000" })]), ACCOUNT)).toEqual({ percent: 99 });
    expect(dmHistorySyncView(status([peer({ cursor: "0", head: "1000" })]), ACCOUNT)).toEqual({ percent: 0 });
  });

  it("counts the pulled share of every device still being worked on", () => {
    const view = dmHistorySyncView(
      status([
        peer({ deviceId: "1".repeat(64), cursor: "10", head: "20" }),
        peer({ deviceId: "2".repeat(64), cursor: "0", head: "20" }),
        peer({ deviceId: "3".repeat(64), cursor: "50", head: "50" }),
      ]),
      ACCOUNT,
    );
    expect(view).toEqual({ percent: 25 });
  });

  it("leaves out a device whose last attempt failed: the backend retries it, and its code is nothing to act on", () => {
    expect(dmHistorySyncView(status([peer({ cursor: "1", head: "9", error: "peer_busy" })]), ACCOUNT)).toBeNull();
    const view = dmHistorySyncView(
      status([
        peer({ deviceId: "1".repeat(64), cursor: "1", head: "9", error: "history_timeout" }),
        peer({ deviceId: "2".repeat(64), cursor: "5", head: "10" }),
      ]),
      ACCOUNT,
    );
    expect(view).toEqual({ percent: 50 });
  });

  it("reads positions past the safe integer range exactly", () => {
    const head = "18446744073709551615";
    expect(dmHistorySyncView(status([peer({ cursor: "9223372036854775808", head })]), ACCOUNT)).toEqual({ percent: 50 });
  });
});
