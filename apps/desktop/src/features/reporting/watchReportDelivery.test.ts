import { afterEach, expect, it, vi } from "vitest";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { reportDelivery } from "../../bridge/reportingBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { watchReportDelivery } from "./watchReportDelivery";

const seen = vi.hoisted(() => ({
  changed: null as null | ((event: AppInvalidatedEvent) => void),
  stop: vi.fn(),
}));
vi.mock("../../state/canonical/canonicalStore", () => ({
  canonicalStore: {
    getState: () => ({
      loadState: {
        kind: "ready",
        snapshot: { account: { state: "ready", accountId: "account" } },
      },
    }),
  },
}));
vi.mock("../../bridge/reportingBridge", () => ({ reportDelivery: vi.fn() }));
vi.mock("../../shared/ui/overlay/toast", () => ({ toast: { show: vi.fn() } }));
vi.mock("../../bridge/stateEvents", () => ({
  fullFromElsewhere: (event: AppInvalidatedEvent) => event.full && event.fullCause !== "command",
  listenForInvalidations: vi.fn(async (changed) => {
    seen.changed = changed;
    return seen.stop;
  }),
}));

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  seen.changed = null;
});

it("rechecks pending delivery on the dedicated report event and stops after receipt", async () => {
  vi.useFakeTimers();
  vi.mocked(reportDelivery)
    .mockResolvedValueOnce({ received: false } as never)
    .mockResolvedValueOnce({ received: true } as never);
  watchReportDelivery("account", "space", "report", "Received");
  await Promise.resolve();
  await Promise.resolve();
  expect(reportDelivery).toHaveBeenCalledTimes(1);
  const event = {
    accountId: "account",
    full: false,
    scopes: [{ kind: "space", spaceId: "space" }],
  } as AppInvalidatedEvent;
  seen.changed?.(event);
  await Promise.resolve();
  expect(reportDelivery).toHaveBeenCalledTimes(1);
  seen.changed?.({ ...event, scopes: [{ kind: "spaceReports", spaceId: "space" }] });
  await Promise.resolve();
  await Promise.resolve();
  expect(reportDelivery).toHaveBeenCalledTimes(2);
  expect(toast.show).toHaveBeenCalledWith({
    tone: "positive",
    title: "Received",
    dedupeKey: "report-delivery:report",
  });
  expect(seen.stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});
