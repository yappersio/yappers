import { afterEach, describe, expect, it, vi } from "vitest";

import { useMemoryIndexedDb, useSlot } from "../../test/scopedStorage";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("notification storage per account", () => {
  it("does not show account A's Space levels to account B", async () => {
    const local = useSlot(SLOT_A);
    vi.resetModules();
    const a = await import("./notificationLevels");
    a.setSpaceNotificationLevel("space-1", "mentions");
    expect(a.notificationLevelsStore.getState().levels).toEqual({ "space-1": "mentions" });

    useSlot(SLOT_B, local);
    vi.resetModules();
    const b = await import("./notificationLevels");
    expect(b.notificationLevelsStore.getState().levels).toEqual({});
  });

  it("opens a separate device inbox per account", async () => {
    const local = useSlot(SLOT_A);
    const { opened } = useMemoryIndexedDb();
    vi.resetModules();
    const a = await import("./deviceInboxDatabase");
    await a.writeDeviceInbox("account-1", { rows: ["from A"] });
    expect(await a.readDeviceInbox("account-1")).toEqual({ rows: ["from A"] });

    useSlot(SLOT_B, local);
    vi.resetModules();
    const b = await import("./deviceInboxDatabase");
    expect(await b.readDeviceInbox("account-1")).toBeUndefined();
    expect(opened).toEqual([`yappers-device-inbox@${SLOT_A}`, `yappers-device-inbox@${SLOT_B}`]);
  });
});
