import assert from "node:assert/strict";
import {
  persistedInboxMatches,
  smokeStepOutcome,
  parseNotificationSmokeArgs,
  gatingStepsPassed,
} from "./notification-smoke-state.mjs";

const pending = { id: "mention", count: 1, outcome: null, acknowledgedAt: null };
const before = {
  bell: 1,
  rows: [{ id: "mention", count: 1, outcome: "pending", acknowledged: "false" }],
};
assert.equal(persistedInboxMatches(undefined, before), false);
assert.equal(persistedInboxMatches({ version: 1, items: [] }, before), false);
assert.equal(persistedInboxMatches({ version: 1, items: [pending] }, before), true);
const read = { bell: 0, rows: [{ ...before.rows[0], outcome: "read" }] };
assert.equal(
  persistedInboxMatches({ version: 1, items: [pending] }, read),
  false,
  "an old committed snapshot cannot satisfy an updated UI while the write is debounced",
);
assert.equal(
  persistedInboxMatches({ version: 1, items: [{ ...pending, outcome: "read" }] }, read),
  true,
);
assert.equal(
  persistedInboxMatches({ version: 1, items: [{ ...pending, count: 2 }] }, before),
  false,
);
const gating = Array.from({ length: 7 }, (_, i) => ({ number: i + 1, status: "passed" }));
assert.deepEqual(smokeStepOutcome(8, "failed"), { status: "expected-pending", observed: "fail" });
assert.deepEqual(smokeStepOutcome(8, "passed"), { status: "expected-pending", observed: "pass" });
assert.deepEqual(smokeStepOutcome(1, "failed"), { status: "failed" });
assert.deepEqual(parseNotificationSmokeArgs([]), {
  run: undefined,
  pairedDeviceRead: false,
  foreground: false,
});
assert.deepEqual(parseNotificationSmokeArgs(["--run", "test", "--paired-device-read"]), {
  run: "test",
  pairedDeviceRead: true,
  foreground: false,
});
assert.equal(parseNotificationSmokeArgs(["--foreground"]).foreground, true);
assert.throws(() => parseNotificationSmokeArgs(["--foreground", "--foreground"]), /usage/);
assert.throws(() => parseNotificationSmokeArgs(["--run"]), /usage/);
assert.equal(gatingStepsPassed([...gating, { number: 8, status: "expected-pending" }]), true);
assert.equal(gatingStepsPassed(gating.slice(0, 6)), false);
assert.equal(gatingStepsPassed([...gating.slice(0, 6), { number: 7, status: "failed" }]), false);
console.log("Notification smoke state tests passed (pure fixtures; no app launched)");
