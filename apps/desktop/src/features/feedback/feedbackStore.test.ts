import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type {
  FeedbackNotice,
  FeedbackPolicy,
} from "./feedbackModel";
import {
  createFeedbackStore,
  FEEDBACK_ANNOUNCEMENT_TTL_MS,
  MAX_TRANSIENT_FEEDBACK_NOTICES,
  TRANSIENT_FEEDBACK_NOTICE_TTL_MS,
} from "../../state/utility/feedbackStore";

const persistentPolicy: FeedbackPolicy = {
  durability: "persistent",
  dismissal: "explicit-or-canonical-resolution",
};
const transientPolicy: FeedbackPolicy = {
  durability: "transient",
  dismissal: "explicit-or-expiry",
};

function makeNotice({
  accountId = "account-a",
  targetId = "account-a",
  generation = 2,
  code = "profile_refresh_pending",
  policy = persistentPolicy,
}: {
  accountId?: string;
  targetId?: string;
  generation?: number;
  code?: string | null;
  policy?: FeedbackPolicy;
} = {}): FeedbackNotice {
  return {
    owner: {
      accountId,
      surface: "profile",
      targetId,
      generation,
    },
    placement: "entity",
    tone: "degraded",
    message: "profile-refresh-pending",
    code,
    retry: {
      kind: "refresh-snapshot",
      target: { accountId, generation },
    },
    policy,
  };
}

describe("feedback store", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-07-26T12:00:00Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps persistent recovery notices through TTL and transient capacity", () => {
    const store = createFeedbackStore();
    for (let index = 0; index < 5; index += 1) {
      store.getState().publish(
        makeNotice({ code: `persistent-${index}` }),
        `Persistent ${index}`,
      );
    }
    for (let index = 0; index < 5; index += 1) {
      store.getState().publish(
        makeNotice({
          targetId: `transient-${index}`,
          code: `transient-${index}`,
          policy: transientPolicy,
        }),
        `Transient ${index}`,
      );
    }

    expect(
      Object.values(store.getState().notices).filter(
        (candidate) => candidate.policy.durability === "persistent",
      ),
    ).toHaveLength(5);
    expect(
      Object.values(store.getState().notices).filter(
        (candidate) => candidate.policy.durability === "transient",
      ),
    ).toHaveLength(MAX_TRANSIENT_FEEDBACK_NOTICES);

    vi.advanceTimersByTime(TRANSIENT_FEEDBACK_NOTICE_TTL_MS + 1);
    store.getState().pruneExpired();
    expect(Object.values(store.getState().notices)).toHaveLength(5);
    expect(
      Object.values(store.getState().notices).every(
        (candidate) => candidate.policy.durability === "persistent",
      ),
    ).toBe(true);
  });

  it("coalesces and caps only transient notices at three", () => {
    const store = createFeedbackStore();
    const persistent = makeNotice({ code: "persistent" });
    store.getState().publish(persistent, "Persistent");
    for (let index = 1; index <= 3; index += 1) {
      store.getState().publish(
        makeNotice({
          targetId: `transient-${index}`,
          code: `transient-${index}`,
          policy: transientPolicy,
        }),
        `Transient ${index}`,
      );
    }
    store.getState().publish(
      makeNotice({
        targetId: "transient-2",
        generation: 9,
        code: "transient-2",
        policy: transientPolicy,
      }),
      "Transient 2 updated",
    );
    store.getState().publish(
      makeNotice({
        targetId: "transient-4",
        code: "transient-4",
        policy: transientPolicy,
      }),
      "Transient 4",
    );

    const notices = Object.values(store.getState().notices);
    expect(notices).toContainEqual(persistent);
    expect(
      notices.filter(
        (candidate) => candidate.policy.durability === "transient",
      ),
    ).toHaveLength(3);
    expect(
      notices.some((candidate) => candidate.owner.targetId === "transient-1"),
    ).toBe(false);
    expect(
      notices.find((candidate) => candidate.owner.targetId === "transient-2")
        ?.owner.generation,
    ).toBe(9);
  });

  it("coalesces generations by semantic code and preserves different codes", () => {
    const store = createFeedbackStore();
    const first = makeNotice({ generation: 2, code: "same-code" });
    const latest = makeNotice({ generation: 3, code: "same-code" });
    store.getState().publish(first, "First generation");
    store.getState().publish(latest, "Latest generation");
    store.getState().publish(
      makeNotice({ generation: 3, code: "different-code" }),
      "Different outcome",
    );

    expect(Object.values(store.getState().notices)).toHaveLength(2);
    expect(Object.values(store.getState().notices)).toContainEqual(latest);
    store.getState().dismiss(first);
    expect(Object.values(store.getState().notices)).toEqual([
      expect.objectContaining({ code: "different-code" }),
    ]);
  });

  it("rejects an older semantic generation without replacing its announcement", () => {
    const store = createFeedbackStore();
    const newest = makeNotice({ generation: 9, code: "same-code" });
    store.getState().publish(newest, "Newest");
    const announcement = store.getState().announcement;

    store.getState().publish(
      makeNotice({ generation: 3, code: "same-code" }),
      "Stale",
    );

    expect(Object.values(store.getState().notices)).toEqual([newest]);
    expect(store.getState().announcement).toBe(announcement);
    expect(store.getState().nextAnnouncementId).toBe(1);
  });

  it("does not downgrade persistent semantics through equal or newer publish", () => {
    const store = createFeedbackStore();
    store.getState().publish(
      makeNotice({ generation: 5, code: "same-code" }),
      "Persistent",
    );
    store.getState().publish(
      makeNotice({
        generation: 5,
        code: "same-code",
        policy: transientPolicy,
      }),
      "Equal transient",
    );
    store.getState().publish(
      makeNotice({
        generation: 6,
        code: "same-code",
        policy: transientPolicy,
      }),
      "Newer transient",
    );

    expect(Object.values(store.getState().notices)).toEqual([
      expect.objectContaining({
        owner: expect.objectContaining({ generation: 6 }),
        policy: persistentPolicy,
      }),
    ]);
    expect(store.getState().expiresAt).toEqual({});
  });

  it("keeps sibling semantics safe from stale publish and exact dismissal", () => {
    const store = createFeedbackStore();
    const first = makeNotice({ generation: 7, code: "first" });
    const sibling = makeNotice({ generation: 4, code: "sibling" });
    store.getState().publish(first, "First");
    store.getState().publish(sibling, "Sibling");
    store.getState().publish(
      makeNotice({ generation: 2, code: "first" }),
      "Stale first",
    );

    store.getState().dismiss(first);
    expect(Object.values(store.getState().notices)).toEqual([sibling]);
    expect(store.getState().announcement?.text).toBe("Sibling");
  });

  it("sequences repeated announcements and ignores stale clears", () => {
    const store = createFeedbackStore();
    const notice = makeNotice();
    store.getState().publish(notice, "Repeated text");
    const firstId = store.getState().announcement?.id;
    store.getState().publish(
      makeNotice({ generation: 3 }),
      "Repeated text",
    );
    const secondId = store.getState().announcement?.id;

    expect(firstId).toBe(1);
    expect(secondId).toBe(2);
    store.getState().clearAnnouncement(firstId ?? 0);
    expect(store.getState().announcement?.id).toBe(secondId);
    vi.advanceTimersByTime(FEEDBACK_ANNOUNCEMENT_TTL_MS + 1);
    store.getState().pruneExpired();
    expect(store.getState().announcement).toBeNull();
    expect(Object.values(store.getState().notices)).toHaveLength(1);
  });

  it("expires announcement and transient notice independently", () => {
    const store = createFeedbackStore();
    store.getState().publish(
      makeNotice({ policy: transientPolicy }),
      "Temporary",
    );
    vi.advanceTimersByTime(FEEDBACK_ANNOUNCEMENT_TTL_MS + 1);
    store.getState().pruneExpired();
    expect(store.getState().announcement).toBeNull();
    expect(Object.values(store.getState().notices)).toHaveLength(1);

    vi.advanceTimersByTime(
      TRANSIENT_FEEDBACK_NOTICE_TTL_MS -
        FEEDBACK_ANNOUNCEMENT_TTL_MS,
    );
    store.getState().pruneExpired();
    expect(store.getState().notices).toEqual({});
  });

  it("dismisses only matching semantics and clears its announcement", () => {
    const store = createFeedbackStore();
    const first = makeNotice({ code: "first" });
    const second = makeNotice({ code: "second" });
    store.getState().publish(first, "First");
    store.getState().publish(second, "Second");
    store.getState().dismiss(first);

    expect(Object.values(store.getState().notices)).toEqual([second]);
    expect(store.getState().announcement?.text).toBe("Second");
    store.getState().resolve(second);
    expect(store.getState().notices).toEqual({});
    expect(store.getState().announcement).toBeNull();
  });

  it("resets account-scoped feedback without leaking old announcements", () => {
    const store = createFeedbackStore();
    store.getState().publish(makeNotice(), "Account A");
    store.getState().reset();
    store.getState().publish(
      makeNotice({ accountId: "account-b", targetId: "account-b" }),
      "Account B",
    );

    expect(
      Object.values(store.getState().notices).map(
        (candidate) => candidate.owner.accountId,
      ),
    ).toEqual(["account-b"]);
    expect(store.getState().announcement?.owner.accountId).toBe("account-b");
    expect(store.getState().announcement?.id).toBe(2);
  });
});
