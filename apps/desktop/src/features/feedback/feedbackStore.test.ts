import { describe, expect, it } from "vitest";

import type { FeedbackNotice } from "./feedbackModel";
import {
  createFeedbackStore,
  FEEDBACK_NOTICE_TTL_MS,
  MAX_FEEDBACK_NOTICES,
} from "../../state/utility/feedbackStore";

const notice: FeedbackNotice = {
  owner: {
    accountId: "account-a",
    surface: "profile",
    targetId: "account-a",
    generation: 2,
  },
  placement: "entity",
  tone: "degraded",
  message: "profile-refresh-pending",
  code: "profile_refresh_pending",
  retry: {
    kind: "refresh-snapshot",
    target: { accountId: "account-a", generation: 2 },
  },
};

describe("feedback store", () => {
  it("replaces feedback only for the same owner generation", () => {
    const store = createFeedbackStore();
    store.getState().publish(notice, "Saved; refresh pending.");
    store.getState().publish(
      {
        ...notice,
        owner: { ...notice.owner, generation: 3 },
        code: "new_generation",
      },
      "New generation",
    );
    expect(Object.keys(store.getState().notices)).toHaveLength(2);
    store.getState().dismiss(notice.owner);
    expect(Object.values(store.getState().notices)).toEqual([
      expect.objectContaining({ code: "new_generation" }),
    ]);
  });

  it("clears bounded notices and announcement together", () => {
    const store = createFeedbackStore();
    store.getState().publish(notice, "Saved; refresh pending.");
    store.getState().reset();
    expect(store.getState().notices).toEqual({});
    expect(store.getState().announcement).toBeNull();
  });

  it("evicts the oldest owner when the bounded queue is full", () => {
    const store = createFeedbackStore();
    for (let generation = 0; generation < MAX_FEEDBACK_NOTICES + 2; generation += 1) {
      store.getState().publish(
        {
          ...notice,
          owner: { ...notice.owner, generation },
        },
        `Generation ${generation}`,
      );
    }
    expect(store.getState().order).toHaveLength(MAX_FEEDBACK_NOTICES);
    expect(Object.keys(store.getState().notices)).toHaveLength(
      MAX_FEEDBACK_NOTICES,
    );
    expect(store.getState().order[0]).toContain(":2");
  });

  it("expires notices without retaining stale metadata", () => {
    const store = createFeedbackStore();
    const now = Date.now();
    store.getState().publish(notice, "Saved; refresh pending.");
    store.getState().pruneExpired(now + FEEDBACK_NOTICE_TTL_MS + 1);
    expect(store.getState().notices).toEqual({});
    expect(store.getState().order).toEqual([]);
    expect(store.getState().expiresAt).toEqual({});
  });
});
