import { beforeEach, describe, expect, it, vi } from "vitest";

import { listOldData, salvageStatus } from "../../bridge/salvageBridge";
import type { OldData, SalvageStatus } from "../../bridge/salvageBridge";
import { addInboxEvent, rememberInboxObservation } from "../../app/notifications/inboxStore";
import { noteOldDataReminder } from "./oldDataReminder";

vi.mock("../../bridge/salvageBridge", () => ({
  listOldData: vi.fn(),
  salvageStatus: vi.fn(),
}));

const document = { ext: {} as Record<string, unknown>, items: [] as unknown[] };

vi.mock("../../app/notifications/inboxStore", () => ({
  addInboxEvent: vi.fn(),
  inboxStore: { getState: () => ({ document }) },
  rememberInboxObservation: vi.fn(),
}));

const STATUS: SalvageStatus = {
  state: "completed",
  source: "C:\\data\\hub-old",
  accountId: "a".repeat(64),
  oldDeviceId: "b".repeat(64),
  oldDeviceGeneration: 1,
  rootReadable: true,
  rootNeedsPassword: false,
  deviceReadable: true,
  categories: [],
  error: null,
  reminderAtMs: Date.now() - 1,
  updatedAtMs: Date.now() - 30 * 86_400_000,
};

const ROWS: OldData[] = [
  {
    path: "C:\\data\\hub-old",
    name: "hub-old",
    bytes: 1024,
    modifiedMs: 1_700_000_000_000,
    hasDatabase: true,
    hasVault: true,
  },
];

beforeEach(() => {
  vi.mocked(salvageStatus).mockReset();
  vi.mocked(listOldData).mockReset();
  vi.mocked(listOldData).mockResolvedValue(ROWS);
  vi.mocked(addInboxEvent).mockReset();
  vi.mocked(rememberInboxObservation).mockReset();
  document.ext = {};
  document.items = [];
});

describe("the old data notification", () => {
  it("adds one quiet entry when the reminder is due", async () => {
    vi.mocked(salvageStatus).mockResolvedValue(STATUS);
    vi.mocked(addInboxEvent).mockResolvedValue(true);
    await noteOldDataReminder("acct");
    expect(addInboxEvent).toHaveBeenCalledTimes(1);
    expect(addInboxEvent).toHaveBeenCalledWith("acct", expect.objectContaining({
      id: `old-data-reminder:${STATUS.reminderAtMs}`,
      kind: "oldDataReminder",
      source: {
        type: "status",
        key: `old-data-reminder:${STATUS.reminderAtMs}`,
        route: "/settings/contribution",
      },
    }));
    expect(rememberInboxObservation).toHaveBeenCalledWith("oldDataReminder", STATUS.reminderAtMs);
  });

  it("does not add a second entry for the same reminder", async () => {
    vi.mocked(salvageStatus).mockResolvedValue(STATUS);
    document.ext.oldDataReminder = STATUS.reminderAtMs;
    await noteOldDataReminder("acct");
    expect(addInboxEvent).not.toHaveBeenCalled();
  });

  it("keeps quiet when the old folder was removed by hand", async () => {
    vi.mocked(salvageStatus).mockResolvedValue(STATUS);
    vi.mocked(listOldData).mockResolvedValue([
      { ...ROWS[0], path: "C:\\data\\some-other", name: "some-other" },
    ]);
    await noteOldDataReminder("acct");
    expect(addInboxEvent).not.toHaveBeenCalled();
  });

  it("waits until the reminder is due", async () => {
    vi.mocked(salvageStatus).mockResolvedValue({
      ...STATUS,
      reminderAtMs: Date.now() + 86_400_000,
    });
    await noteOldDataReminder("acct");
    expect(addInboxEvent).not.toHaveBeenCalled();
  });

  it("keeps a completed recovery without a reminder quiet", async () => {
    vi.mocked(salvageStatus).mockResolvedValue({ ...STATUS, reminderAtMs: null });
    await noteOldDataReminder("acct");
    expect(addInboxEvent).not.toHaveBeenCalled();
  });
});
