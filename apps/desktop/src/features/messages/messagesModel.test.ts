import { describe, expect, it } from "vitest";

import type {
  ContactSnapshot,
  ConversationMessageSnapshot,
} from "../../bridge/backend";
import {
  chronologicalMessages,
  compareDecimalStrings,
  conversationEligibility,
  highestIncomingArchiveSequence,
  encodeMessageDraft,
  MESSAGE_TEXT_CONTENT_TYPE,
  MESSAGE_TEXT_MAX_BYTES,
  mergeNewestFirstMessages,
} from "./messagesModel";

const contacts: ContactSnapshot[] = [
  contact("accepted", "accepted"),
  contact("pending", "pending"),
  contact("blocked", "blocked"),
];

describe("Classic conversation eligibility", () => {
  it("selects only canonical accepted contacts", () => {
    const result = conversationEligibility(contacts, undefined);
    expect(result.kind).toBe("selection");
    if (result.kind === "selection") {
      expect(result.accepted.map((item) => item.accountId)).toEqual([
        "accepted",
      ]);
    }
  });

  it("opens only an exact accepted target", () => {
    expect(conversationEligibility(contacts, "accepted")).toMatchObject({
      kind: "eligible",
      contact: { accountId: "accepted", state: "accepted" },
    });
  });

  it.each(["pending", "blocked"])(
    "rejects canonical %s relationship state",
    (accountId) => {
      expect(conversationEligibility(contacts, accountId)).toEqual({
        kind: "ineligible",
        reason: "relationship",
      });
    },
  );

  it("rejects a removed or unknown route target", () => {
    expect(conversationEligibility(contacts, "removed")).toEqual({
      kind: "ineligible",
      reason: "missing",
    });
  });
});

describe("conversation history model", () => {
  const newest = message("delivery-3", "3", "outgoing");
  const middle = message("delivery-2", "2", "incoming");
  const oldest = message("delivery-1", "1", "incoming");

  it("deduplicates stable delivery and archive identities", () => {
    const duplicateArchive = {
      ...oldest,
      deliveryId: "another-delivery",
      archiveSeq: middle.archiveSeq,
    };
    expect(
      mergeNewestFirstMessages(
        [newest, middle],
        [middle, duplicateArchive, oldest],
        "older",
      ).map((item) => item.deliveryId),
    ).toEqual(["delivery-3", "delivery-2", "delivery-1"]);
  });

  it("uses a pure adapter for chronological rendering", () => {
    const source = [newest, middle, oldest];
    expect(chronologicalMessages(source).map((item) => item.archiveSeq)).toEqual(
      ["1", "2", "3"],
    );
    expect(source.map((item) => item.archiveSeq)).toEqual(["3", "2", "1"]);
  });

  it("compares and selects decimal strings without Number coercion", () => {
    expect(compareDecimalStrings("9007199254740993", "9007199254740992")).toBe(
      1,
    );
    expect(
      highestIncomingArchiveSequence([
        message("a", "9007199254740992", "incoming"),
        message("b", "18446744073709551614", "incoming"),
        message("c", "18446744073709551615", "outgoing"),
      ]),
    ).toBe("18446744073709551614");
  });

  it("enforces exact UTF-8 composer boundaries", () => {
    expect(MESSAGE_TEXT_CONTENT_TYPE).toBe("text/plain; charset=utf-8");
    expect(encodeMessageDraft("")).toEqual({
      kind: "invalid",
      reason: "empty",
      byteLength: 0,
    });
    expect(encodeMessageDraft("a".repeat(MESSAGE_TEXT_MAX_BYTES))).toMatchObject({
      kind: "valid",
      byteLength: 16_384,
    });
    expect(
      encodeMessageDraft("a".repeat(MESSAGE_TEXT_MAX_BYTES + 1)),
    ).toEqual({
      kind: "invalid",
      reason: "too_large",
      byteLength: 16_385,
    });
    expect(encodeMessageDraft("🙂".repeat(4_096))).toMatchObject({
      kind: "valid",
      byteLength: 16_384,
    });
  });
});

function contact(
  accountId: string,
  state: ContactSnapshot["state"],
): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: state === "pending" ? `${accountId}-request` : null,
    profile: {
      displayName: accountId,
      about: null,
      status: null,
      hasAvatar: false, photoHash: null, banner: null,
      revision: 1,
    },
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
  };
}

function message(
  deliveryId: string,
  archiveSeq: string,
  direction: ConversationMessageSnapshot["direction"],
): ConversationMessageSnapshot {
  return {
    direction,
    peerAccountId: "peer",
    deliveryId,
    packetId: `${deliveryId}-packet`,
    createdAtMs: 100,
    admittedAtMs: 101,
    archiveSeq,
    text: deliveryId,
    replyTo: null,
    attachments: [],
  };
}
