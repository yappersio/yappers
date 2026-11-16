import { describe, expect, it } from "vitest";

import {
  parseDmHistoryShareOutgoing,
  parseDmHistorySharePending,
  parseDmHistoryShareState,
} from "./dmHistoryShareBridge";

const outgoing = {
  requestId: "ab".repeat(16),
  days: 30,
  state: "getting",
  askedAtMs: 1_000,
  expiresAtMs: 2_000,
  imported: 180,
  estimate: 640,
};

const incoming = {
  peerAccountId: "cd".repeat(32),
  requestId: "ef".repeat(16),
  days: 7,
  state: "pending",
  receivedAtMs: 3_000,
  expiresAtMs: 4_000,
  deviceAddedAtMs: 2_500,
};

describe("dm history share bridge", () => {
  it("parses both rows and their optional values", () => {
    expect(parseDmHistoryShareState({ outgoing, incoming })).toEqual({
      outgoing,
      incoming,
    });
    expect(parseDmHistoryShareState({ outgoing: null, incoming: null })).toEqual({
      outgoing: null,
      incoming: null,
    });
    expect(parseDmHistorySharePending([incoming])).toEqual([incoming]);
  });

  it("rejects a state outside the protocol's closed sets", () => {
    expect(() => parseDmHistoryShareOutgoing({ ...outgoing, state: "declined" })).toThrow();
    expect(() => parseDmHistoryShareOutgoing({ ...outgoing, days: 3_651 })).toThrow();
    expect(() =>
      parseDmHistoryShareState({ outgoing: null, incoming: { ...incoming, state: "declined" } }),
    ).toThrow();
  });

  it("rejects a row with another field or a bad id", () => {
    expect(() => parseDmHistoryShareOutgoing({ ...outgoing, grant: "x" })).toThrow();
    expect(() => parseDmHistoryShareOutgoing({ ...outgoing, requestId: "nope" })).toThrow();
    expect(() => parseDmHistorySharePending({})).toThrow();
  });
});
