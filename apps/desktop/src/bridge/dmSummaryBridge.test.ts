import { expect, it } from "vitest";

import { parseDmSummaryPages } from "./dmSummaryBridge";

const peer = "a".repeat(64);
const page = { revision: 4, locked: false, messages: [], nextBeforeSeq: null, readThroughSeq: null, readThroughCreatedAtMs: null };

it("parses a row's page or its error code, and refuses a row with both or neither", () => {
  expect(parseDmSummaryPages([
    { peerAccountId: peer, page, errorCode: null },
    { peerAccountId: "b".repeat(64), page: null, errorCode: "message_history_failed" },
  ])).toEqual([
    { peerAccountId: peer, page, errorCode: null },
    { peerAccountId: "b".repeat(64), page: null, errorCode: "message_history_failed" },
  ]);
  expect(() => parseDmSummaryPages([{ peerAccountId: peer, page, errorCode: "x_failed" }])).toThrow();
  expect(() => parseDmSummaryPages([{ peerAccountId: peer, page: null, errorCode: null }])).toThrow();
  expect(() => parseDmSummaryPages([{ peerAccountId: "nope", page, errorCode: null }])).toThrow();
});
