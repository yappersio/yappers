import { describe, expect, it } from "vitest";

import type { DmHistoryShareOutgoing } from "../../../bridge/dmHistoryShareBridge";
import {
  approvalState,
  dialogStep,
  incomingIsLive,
  progressText,
  rangeText,
  stepIsRunning,
} from "./model";

const outgoing = (state: DmHistoryShareOutgoing["state"], extra: Partial<DmHistoryShareOutgoing> = {}): DmHistoryShareOutgoing => ({
  requestId: "ab".repeat(16),
  days: 30,
  state,
  askedAtMs: 1_000,
  expiresAtMs: 2_000,
  imported: 3,
  estimate: 10,
  ...extra,
});

const copy = {
  range7: "7",
  range30: "30",
  range90: "90",
  rangeAll: "all",
  rangeDays: (days: number) => `${days} days`,
};

describe("history request dialog", () => {
  it("has no declined step: an asked row waits until its own expiry and then reads no answer", () => {
    expect(dialogStep(null, 1_500)).toBe("choose");
    expect(dialogStep(outgoing("asked"), 1_500)).toBe("waiting");
    expect(dialogStep(outgoing("asked"), 2_000)).toBe("noAnswer");
    expect(dialogStep(outgoing("expired"), 1_500)).toBe("noAnswer");
  });

  it("maps every finished state to its own step and keeps only waiting and getting running", () => {
    expect(dialogStep(outgoing("getting"), 1_500)).toBe("getting");
    expect(dialogStep(outgoing("done"), 1_500)).toBe("done");
    expect(dialogStep(outgoing("ended"), 1_500)).toBe("ended");
    expect(stepIsRunning("waiting")).toBe(true);
    expect(stepIsRunning("getting")).toBe(true);
    for (const step of ["choose", "done", "ended", "noAnswer"] as const) {
      expect(stepIsRunning(step)).toBe(false);
    }
  });

  it("names any range the friend's prompt carries", () => {
    expect(rangeText(copy, 7)).toBe("7");
    expect(rangeText(copy, 30)).toBe("30");
    expect(rangeText(copy, 90)).toBe("90");
    expect(rangeText(copy, 0)).toBe("all");
    expect(rangeText(copy, 12)).toBe("12 days");
  });

  it("never invents a total when the friend sent no estimate", () => {
    expect(progressText(4, 12)).toEqual({ done: 4, total: 12 });
    expect(progressText(4, null)).toEqual({ done: 4, total: null });
    expect(progressText(4, 0)).toEqual({ done: 4, total: null });
  });

  it("keeps a pending request live only inside its seven days and folds approved into the ask", () => {
    const incoming = {
      peerAccountId: "aa".repeat(32),
      requestId: "bb".repeat(16),
      days: 7,
      state: "pending" as const,
      receivedAtMs: 1_000,
      expiresAtMs: 2_000,
      deviceAddedAtMs: null,
    };
    expect(incomingIsLive(incoming, 1_999)).toBe(true);
    expect(incomingIsLive(incoming, 2_000)).toBe(false);
    expect(approvalState({ ...incoming, state: "approved" })).toBe("pending");
    expect(approvalState({ ...incoming, state: "sending" })).toBe("sending");
    expect(approvalState({ ...incoming, state: "sent" })).toBe("sent");
    expect(approvalState({ ...incoming, state: "stopped" })).toBe("stopped");
  });
});
