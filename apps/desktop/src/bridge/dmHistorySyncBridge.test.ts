import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DM_HISTORY_SYNC_CHANGED_EVENT,
  MAX_DM_HISTORY_PEERS,
  getDmHistorySyncStatus,
  listenForDmHistorySyncStatus,
  parseDmHistorySyncStatus,
} from "./dmHistorySyncBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const peer = {
  deviceId: "2".repeat(64),
  deviceGeneration: 3,
  cursor: "18446744073709551614",
  head: "18446744073709551615",
  syncing: true,
  error: null,
};
const status = {
  accountId: "1".repeat(64),
  sessionId: 7,
  running: true,
  peers: [peer],
  routeError: null,
};
const stopped = { accountId: null, sessionId: 7, running: false, peers: [], routeError: null };

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("parseDmHistorySyncStatus", () => {
  it("reads a running status with its devices, and a stopped one", () => {
    expect(parseDmHistorySyncStatus(status)).toEqual(status);
    expect(parseDmHistorySyncStatus({ ...status, peers: [{ ...peer, error: "peer_busy" }], routeError: "local_authority_unavailable" })).toMatchObject({
      peers: [{ error: "peer_busy" }],
      routeError: "local_authority_unavailable",
    });
    expect(parseDmHistorySyncStatus(stopped)).toEqual(stopped);
  });

  it("refuses a status that is not exactly what the backend sends", () => {
    for (const bad of [
      null,
      { ...status, extra: true },
      { ...status, accountId: "short" },
      { ...status, sessionId: "7" },
      { ...status, sessionId: -1 },
      { ...status, running: "yes" },
      { ...status, peers: "none" },
      { ...status, peers: Array.from({ length: MAX_DM_HISTORY_PEERS + 1 }, () => peer) },
      { ...status, peers: [{ ...peer, extra: true }] },
      { ...status, peers: [{ ...peer, deviceId: "short" }] },
      { ...status, peers: [{ ...peer, deviceGeneration: -1 }] },
      { ...status, peers: [{ ...peer, cursor: 5 }] },
      { ...status, peers: [{ ...peer, cursor: "05" }] },
      { ...status, peers: [{ ...peer, head: "18446744073709551616" }] },
      { ...status, peers: [{ ...peer, syncing: 1 }] },
      { ...status, peers: [{ ...peer, error: "" }] },
      { ...status, routeError: "" },
      // No network runs: no devices, no route error.
      { ...stopped, peers: [peer] },
      { ...stopped, routeError: "local_authority_unavailable" },
    ]) {
      expect(() => parseDmHistorySyncStatus(bad)).toThrow();
    }
  });
});

describe("the sync status commands", () => {
  it("reads the status once", async () => {
    vi.mocked(invoke).mockResolvedValue(status);
    await expect(getDmHistorySyncStatus()).resolves.toEqual(status);
    expect(invoke).toHaveBeenCalledWith("get_dm_history_sync_status");
    vi.mocked(invoke).mockResolvedValue({ ...status, running: "yes" });
    await expect(getDmHistorySyncStatus()).rejects.toThrow();
  });

  it("hands on well-formed events and drops malformed ones", async () => {
    let deliver: (event: { payload: unknown }) => void = () => undefined;
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
      deliver = handler as typeof deliver;
      return () => undefined;
    });
    const seen: unknown[] = [];
    await listenForDmHistorySyncStatus((next) => seen.push(next));
    expect(listen).toHaveBeenCalledWith(DM_HISTORY_SYNC_CHANGED_EVENT, expect.any(Function));
    deliver({ payload: { ...status, extra: true } });
    deliver({ payload: status });
    expect(seen).toEqual([status]);
  });
});
