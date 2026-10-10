import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DM_TYPING_CHANGED_EVENT,
  listenForDmTyping,
  parseDmTypingChanged,
  sendDmTyping,
} from "./dmTypingBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const ACCOUNT = "1".repeat(64);
const PEER = "2".repeat(64);

const change = {
  accountId: ACCOUNT,
  sessionId: "3",
  networkGeneration: "4",
  typingGeneration: "5",
  peerAccountId: PEER,
  active: true,
  reset: false,
};
const reset = { ...change, peerAccountId: null, active: false, reset: true };

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("sendDmTyping", () => {
  it("names the friend and whether this device types, and reads the answer", async () => {
    const response = { accountId: ACCOUNT, sessionId: "3", networkGeneration: "4", outcome: "coalesced" };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(sendDmTyping(PEER, true)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("send_dm_typing", { peerAccountId: PEER, active: true });
  });

  it("refuses a malformed friend or flag before invoking, and a malformed answer after", async () => {
    await expect(sendDmTyping("bad", true)).rejects.toThrow("peerAccountId is invalid");
    await expect(sendDmTyping(PEER, "yes" as never)).rejects.toThrow("active is invalid");
    expect(invoke).not.toHaveBeenCalled();
    for (const bad of [
      { accountId: ACCOUNT, sessionId: "3", networkGeneration: "4", outcome: "queued" },
      { accountId: ACCOUNT, sessionId: 3, networkGeneration: "4", outcome: "written" },
      { accountId: ACCOUNT, sessionId: "3", networkGeneration: "4", outcome: "written", extra: 1 },
    ]) {
      vi.mocked(invoke).mockResolvedValue(bad);
      await expect(sendDmTyping(PEER, false)).rejects.toThrow();
    }
  });
});

describe("parseDmTypingChanged", () => {
  it("reads a change of a friend and a reset", () => {
    expect(parseDmTypingChanged(change)).toEqual(change);
    expect(parseDmTypingChanged(reset)).toEqual(reset);
    const idle = { ...reset, accountId: null, typingGeneration: null };
    expect(parseDmTypingChanged(idle)).toEqual(idle);
    const unowned = { ...reset, typingGeneration: null };
    expect(parseDmTypingChanged(unowned)).toEqual(unowned);
  });

  it("refuses an event that is not exactly what the backend sends", () => {
    for (const bad of [
      null,
      { ...change, extra: true },
      { ...change, accountId: "short" },
      { ...change, sessionId: "01" },
      { ...change, sessionId: 3 },
      { ...change, networkGeneration: "18446744073709551616" },
      { ...change, typingGeneration: "-1" },
      { ...change, active: "yes" },
      // A change names the friend, the account and the owner it came from.
      { ...change, peerAccountId: null },
      { ...change, accountId: null, typingGeneration: null },
      { ...change, typingGeneration: null },
      // A reset names nobody and ends everyone.
      { ...reset, peerAccountId: PEER },
      { ...reset, active: true },
      // A typing owner exists only for an account.
      { ...reset, accountId: null },
    ]) {
      expect(() => parseDmTypingChanged(bad)).toThrow();
    }
  });
});

describe("listenForDmTyping", () => {
  it("hands on well-formed events and drops malformed ones", async () => {
    let deliver: (event: { payload: unknown }) => void = () => undefined;
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
      deliver = handler as typeof deliver;
      return () => undefined;
    });
    const seen: unknown[] = [];
    await listenForDmTyping((event) => seen.push(event));
    expect(listen).toHaveBeenCalledWith(DM_TYPING_CHANGED_EVENT, expect.any(Function));
    deliver({ payload: { ...change, extra: true } });
    deliver({ payload: change });
    deliver({ payload: "nonsense" });
    expect(seen).toEqual([change]);
  });
});
