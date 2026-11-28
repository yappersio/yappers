import { describe, expect, it } from "vitest";
import type { AppInvalidatedEvent, InvalidationScope } from "../bridge/stateEvents";
import {
  activityForInvalidation, mailboxActivity, reportReadReceipt, subscribeReadReceipts,
} from "./deviceActivity";

const event = (scopes: InvalidationScope[]): AppInvalidatedEvent => ({
  revision: 1, accountId: "a".repeat(64), sessionId: 1, full: false, fullCause: null, scopes,
});
const peer = "b".repeat(64);

describe("Devices activity mapping", () => {
  it("maps a delivery to a sent DM and an unrelated conversation to a received DM", () => {
    expect(activityForInvalidation(event([{ kind: "delivery", peerAccountId: peer,
      deliveryId: "d".repeat(24) }]))).toEqual([{ kind: "dm_out", peerAccountId: peer }]);
    expect(activityForInvalidation(event([{ kind: "conversation", peerAccountId: peer }])))
      .toEqual([{ kind: "dm_in", peerAccountId: peer }]);
  });

  it("never reports the same peer both sent and received in one event", () => {
    expect(activityForInvalidation(event([
      { kind: "conversation", peerAccountId: peer },
      { kind: "delivery", peerAccountId: peer, deliveryId: "d".repeat(24) },
    ]))).toEqual([{ kind: "dm_out", peerAccountId: peer }]);
  });

  it("maps a Space channel or thread scope to one Space signal", () => {
    const spaceId = "c".repeat(64);
    expect(activityForInvalidation(event([
      { kind: "spaceChannel", spaceId, channelId: "e".repeat(64) },
      { kind: "spaceThread", spaceId, channelId: "e".repeat(64), thread: "f".repeat(64) },
    ]))).toEqual([{ kind: "space", spaceId }]);
  });

  it("reports a mailbox fetch only when the check time moves", () => {
    expect(mailboxActivity({ mailboxCheckedAtMs: null }, { mailboxCheckedAtMs: 10 })).toBe(true);
    expect(mailboxActivity({ mailboxCheckedAtMs: 10 }, { mailboxCheckedAtMs: 10 })).toBe(false);
    expect(mailboxActivity({ mailboxCheckedAtMs: 10 }, { mailboxCheckedAtMs: null })).toBe(false);
  });

  it("hands a local read receipt to a subscriber and stops after unsubscription", () => {
    const seen: string[] = [];
    const stop = subscribeReadReceipts((id) => seen.push(id));
    reportReadReceipt(peer);
    stop();
    reportReadReceipt("d".repeat(64));
    expect(seen).toEqual([peer]);
  });
});
