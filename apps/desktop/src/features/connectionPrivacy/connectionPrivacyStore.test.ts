import { beforeEach, describe, expect, it, vi } from "vitest";
const bridge = vi.hoisted(() => ({ getConnectionPrivacy: vi.fn(), setConnectionPrivacy: vi.fn() }));
vi.mock("../../bridge/connectionPrivacyBridge", () => bridge);
const standard = { connectionPrivacy: "standard", configured: true, readFailed: false, applies: true, linkPreviewsDefault: true };
const privateChoice = { ...standard, connectionPrivacy: "private", linkPreviewsDefault: false };

beforeEach(() => { vi.resetModules(); vi.resetAllMocks(); });

async function state() {
  return import("./connectionPrivacyStore");
}

describe("loading and applying device privacy", () => {
  it("keeps a failed settings read and warns once across reloads", async () => {
    const store = await state();
    bridge.getConnectionPrivacy.mockResolvedValue({ ...privateChoice, configured: false, readFailed: true });
    await store.loadConnectionPrivacy();
    expect(store.connectionPrivacyStore.getState().settings?.readFailed).toBe(true);
    expect(store.takePrivacyReadNotice()).toBe(true);
    await store.loadConnectionPrivacy();
    expect(store.takePrivacyReadNotice()).toBe(false);
  });

  it("keeps the failure code when the startup read fails", async () => {
    const store = await state();
    bridge.getConnectionPrivacy.mockRejectedValue({ code: "connection_privacy_unavailable" });
    await store.loadConnectionPrivacy();
    expect(store.connectionPrivacyStore.getState().error).toBe("connection_privacy_unavailable");
  });

  it("ignores an older startup response after a saved choice", async () => {
    const store = await state();
    let resolve!: (value: typeof standard) => void;
    bridge.getConnectionPrivacy.mockReturnValue(new Promise(done => { resolve = done; }));
    const load = store.loadConnectionPrivacy();
    bridge.setConnectionPrivacy.mockResolvedValue(privateChoice);
    await store.saveConnectionPrivacy("private");
    resolve(standard);
    await load;
    expect(store.connectionPrivacyStore.getState().settings).toEqual(privateChoice);
  });

  it("reconciles a saved choice when the network restart failed", async () => {
    const store = await state();
    bridge.getConnectionPrivacy.mockResolvedValue(privateChoice);
    bridge.setConnectionPrivacy.mockRejectedValue({ code: "connection_privacy_restart" });
    await expect(store.saveConnectionPrivacy("private")).rejects.toEqual({ code: "connection_privacy_restart" });
    expect(store.connectionPrivacyStore.getState().settings).toEqual(privateChoice);
  });
});
