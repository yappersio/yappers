import { expect, it } from "vitest";
import { createPushFeedback } from "./pushFeedback";
import type { PushSettings } from "../../bridge/pushSettingsBridge";
const snapshot = (revision: number, enabled: boolean, state: PushSettings["state"]): PushSettings => ({
  revision, enabled, explicit: enabled, defaultReason: "none", state,
  reason: state === "unsupported" ? "no native push" : null, attempts: state === "failed" ? 8 : null,
});
it("joins a completion that arrives before its command reply without showing stale pending feedback", () => {
  const feedback = createPushFeedback(), request = feedback.begin(true);
  expect(feedback.observe(snapshot(4, true, "registered"))).toBeNull();
  expect(feedback.acknowledge(request, snapshot(3, true, "pending"))).toBe("enabled");
  expect(feedback.observe(snapshot(5, true, "registered"))).toBeNull();
});
it("only the latest switch owns a result, and its old reply cannot settle a newer choice", () => {
  const feedback = createPushFeedback(), old = feedback.begin(true), current = feedback.begin(false);
  expect(feedback.acknowledge(old, snapshot(1, true, "registered"))).toBeNull();
  expect(feedback.fail(old)).toBeNull();
  expect(feedback.acknowledge(current, snapshot(2, false, "pending"))).toBe("pending");
  expect(feedback.observe(snapshot(3, true, "registered"))).toBeNull();
  expect(feedback.observe(snapshot(4, false, "off"))).toBe("disabled");
});
it("reports the retry end state once and stays quiet for background changes", () => {
  const feedback = createPushFeedback();
  expect(feedback.observe(snapshot(1, true, "unsupported"))).toBeNull();
  const request = feedback.begin(true);
  expect(feedback.acknowledge(request, snapshot(2, true, "pending"))).toBe("pending");
  expect(feedback.observe(snapshot(3, true, "failed"))).toBe("failed");
  expect(feedback.observe(snapshot(4, true, "failed"))).toBeNull();
});
