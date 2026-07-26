import { describe, expect, it } from "vitest";

import { feedbackStore } from "../../state/utility/feedbackStore";
import { utilityStore } from "../../state/utility/utilityStore";

describe("account recovery ownership", () => {
  it("normal utility and feedback stores expose synchronous reset boundaries", () => {
    utilityStore.getState().openInspector({
      kind: "network-activity",
      target: { scope: "recent" },
      origin: "activity-trigger",
    });
    feedbackStore.getState().publish(
      {
        owner: {
          accountId: "a",
          surface: "account",
          targetId: "a",
          generation: 1,
        },
        placement: "account",
        tone: "danger",
        message: "profile-refresh-pending",
        code: "backend_unavailable",
        retry: null,
        policy: {
          durability: "persistent",
          dismissal: "explicit-or-canonical-resolution",
        },
      },
      "Recovery",
    );

    utilityStore.getState().reset();
    feedbackStore.getState().reset();
    expect(utilityStore.getState().inspector.status).toBe("closed");
    expect(feedbackStore.getState().notices).toEqual({});
  });
});
