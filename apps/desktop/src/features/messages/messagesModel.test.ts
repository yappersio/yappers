import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { conversationEligibility } from "./messagesModel";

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
      hasAvatar: false,
      revision: 1,
    },
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
  };
}
