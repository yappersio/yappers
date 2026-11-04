import { beforeEach, describe, expect, it, vi } from "vitest";
const bridge = vi.hoisted(() => ({ getConnectionPrivacy: vi.fn(), setConnectionPrivacy: vi.fn() }));
vi.mock("../../bridge/connectionPrivacyBridge", () => bridge);
const standard = { connectionPrivacy: "standard", configured: true, readFailed: false, applies: true, linkPreviewsDefault: true };
const privateChoice = { ...standard, connectionPrivacy: "private", linkPreviewsDefault: false };

beforeEach(() => { vi.resetModules(); vi.resetAllMocks(); });

async function stores() {
  const connection = await import("./connectionPrivacyStore");
  const { linkPolicyStore: links } = await import("../messageBody/linkPolicyStore");
  return { ...connection, links };
}

describe("loading and applying device privacy", () => {
  it("keeps a failed settings read private and warns once across reloads", async () => {
    const state = await stores();
    bridge.getConnectionPrivacy.mockResolvedValue({ ...privateChoice, configured: false, readFailed: true });
    await state.loadConnectionPrivacy();
    expect(state.links.getState().policy.previews).toBe(false);
    expect(state.takePrivacyReadNotice()).toBe(true);
    await state.loadConnectionPrivacy();
    expect(state.takePrivacyReadNotice()).toBe(false);
  });

  it("does not fetch previews before a failed startup read", async () => {
    const state = await stores();
    bridge.getConnectionPrivacy.mockRejectedValue({ code: "connection_privacy_unavailable" });
    expect(state.links.getState().policy.previews).toBe(false);
    await state.loadConnectionPrivacy();
    expect(state.connectionPrivacyStore.getState().error).toBe("connection_privacy_unavailable");
    expect(state.links.getState().policy.previews).toBe(false);
  });

  it("ignores an older startup response after a saved choice", async () => {
    const state = await stores();
    let resolve!: (value: typeof standard) => void;
    bridge.getConnectionPrivacy.mockReturnValue(new Promise(done => { resolve = done; }));
    const load = state.loadConnectionPrivacy();
    bridge.setConnectionPrivacy.mockResolvedValue(privateChoice);
    await state.saveConnectionPrivacy("private");
    resolve(standard);
    await load;
    expect(state.connectionPrivacyStore.getState().settings).toEqual(privateChoice);
    expect(state.links.getState().policy.previews).toBe(false);
  });

  it("holds previews off while Private is saving and restores Standard on a refused write", async () => {
    const state = await stores();
    bridge.getConnectionPrivacy.mockResolvedValue(standard);
    await state.loadConnectionPrivacy();
    let reject!: (reason: unknown) => void;
    bridge.setConnectionPrivacy.mockReturnValue(new Promise((_, fail) => { reject = fail; }));
    const save = state.saveConnectionPrivacy("private");
    expect(state.links.getState().policy.previews).toBe(false);
    reject({ code: "connection_privacy_unavailable" });
    await expect(save).rejects.toEqual({ code: "connection_privacy_unavailable" });
    expect(state.links.getState().policy.previews).toBe(true);
  });

  it("reconciles a saved choice when the network restart failed", async () => {
    const state = await stores();
    bridge.getConnectionPrivacy.mockResolvedValue(privateChoice);
    bridge.setConnectionPrivacy.mockRejectedValue({ code: "connection_privacy_restart" });
    await expect(state.saveConnectionPrivacy("private")).rejects.toEqual({ code: "connection_privacy_restart" });
    expect(state.connectionPrivacyStore.getState().settings).toEqual(privateChoice);
    expect(state.links.getState().policy.previews).toBe(false);
  });

  it("keeps the reader's explicit preview choice in Private", async () => {
    const state = await stores();
    state.links.getState().setPreviews(true);
    bridge.setConnectionPrivacy.mockResolvedValue(privateChoice);
    await state.saveConnectionPrivacy("private");
    expect(state.links.getState().policy.previews).toBe(true);
  });
});
