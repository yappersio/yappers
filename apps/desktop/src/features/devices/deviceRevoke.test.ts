import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import type { AppSnapshot, DeviceRevokeResponse, DeviceSnapshot } from "../../bridge/backend";
import { deleteDeviceMessages, getAppSnapshot, revokeDevice } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { createConfirmQueue } from "../../shared/ui/overlay/confirmQueue";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { feedbackStore } from "../../state/utility/feedbackStore";
import {
  deviceRevokeRequest,
  revokeDeviceAction,
  type DeviceCleanupChoice,
  type DeviceRevokeContext,
} from "./deviceRevoke";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  revokeDevice: vi.fn(),
  getAppSnapshot: vi.fn(),
  deleteDeviceMessages: vi.fn(),
}));

const ACCOUNT = "account-a";
const TARGET = { deviceId: "device-a", deviceGeneration: 2 };
let revision = 100;

function appSnapshot(status: DeviceSnapshot["status"], accountId = ACCOUNT): AppSnapshot {
  revision += 1;
  return {
    revision,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: { state: "ready" },
      },
    account: {
      state: "ready",
      accountId,
      deviceId: "local-device",
      deviceGeneration: 1,
      isAdmin: true,
      backupPending: false,
      profile: null,
      friendInvite: null,
      contacts: [],
      devices: {
        manifestId: "manifest-a",
        items: [
          {
            ...TARGET,
            status,
            isLocal: false,
            irohEndpointId: null,
            name: null,
            platform: null,
            addedAtMs: null,
            lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
          },
        ],
      },
    },
  };
}

function answer(overrides: Partial<DeviceRevokeResponse> = {}): DeviceRevokeResponse {
  return {
    revision: 9,
    snapshot: null,
    ...TARGET,
    manifestId: "manifest-b",
    frozenSeq: 3,
    viewRefreshDegraded: false,
    networkRefreshFailed: false,
    snapshotRefreshFailed: false,
    ...overrides,
  };
}

function context(overrides: Partial<DeviceRevokeContext> = {}): DeviceRevokeContext {
  return {
    accountId: ACCOUNT,
    target: TARGET,
    name: "Device device-a",
    text: enCatalog.devices,
    onSnapshot: vi.fn(),
    ...overrides,
  };
}

const signal = new AbortController().signal;

beforeEach(() => {
  vi.mocked(revokeDevice).mockReset();
  vi.mocked(getAppSnapshot).mockReset();
  vi.mocked(deleteDeviceMessages).mockReset();
  feedbackStore.getState().reset();
});

describe("deviceRevokeRequest", () => {
  it("asks a danger question that names the device and what it loses", () => {
    const request = deviceRevokeRequest(context());
    expect(request.title).toBe("Revoke Device device-a?");
    expect(request.confirmLabel).toBe("Revoke device");
    expect(request.tone).toBe("danger");
    expect(request.description).toContain("can't read new messages");
    expect(request.description).toContain("keeps what it has");
    expect(request.typeToConfirm).toBeUndefined();
  });

  it("asks in Turkish too", () => {
    const request = deviceRevokeRequest(
      context({ text: trCatalog.devices, name: "device-a cihaz\u0131" }),
    );
    expect(request.confirmLabel).toBe("Cihaz\u0131 kald\u0131r");
    expect(request.title).toContain("kald\u0131r\u0131ls\u0131n m\u0131?");
  });

  it("revokes nothing while it is only asked, and only through the confirmed action", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(answer({ snapshot: appSnapshot("revoked") }));
    const queue = createConfirmQueue();
    const request = deviceRevokeRequest(context());
    const pending = queue.enqueue(request);
    expect(queue.head()?.request.tone).toBe("danger");
    expect(revokeDevice).not.toHaveBeenCalled();

    // Cancel: the promise resolves cancelled and the device is untouched.
    const head = queue.head();
    expect(head).not.toBeNull();
    queue.settle(head?.id ?? -1, { status: "cancelled" });
    await expect(pending).resolves.toEqual({ status: "cancelled" });
    expect(revokeDevice).not.toHaveBeenCalled();

    // Confirm: the host runs the action.
    await expect(request.action?.(signal)).resolves.toMatchObject({ ok: true });
    expect(revokeDevice).toHaveBeenCalledExactlyOnceWith("device-a", 2, undefined);
  });

  it("goes stale when the device stops being an active one", () => {
    const request = deviceRevokeRequest(context());
    canonicalStore.getState().acceptSnapshot(appSnapshot("active"));
    expect(request.target?.isCurrent()).toBe(true);
    canonicalStore.getState().acceptSnapshot(appSnapshot("revoked"));
    expect(request.target?.isCurrent()).toBe(false);
    canonicalStore.getState().acceptSnapshot(appSnapshot("active", "account-b"));
    expect(request.target?.isCurrent()).toBe(false);
  });
});

describe("revokeDeviceAction", () => {
  it("hands the answer's snapshot to the app", async () => {
    const snapshot = appSnapshot("revoked");
    const onSnapshot = vi.fn();
    vi.mocked(revokeDevice).mockResolvedValue(answer({ snapshot }));
    await expect(revokeDeviceAction(context({ onSnapshot }))).resolves.toMatchObject({ ok: true });
    expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(snapshot);
    expect(getAppSnapshot).not.toHaveBeenCalled();
    expect(feedbackStore.getState().order).toEqual([]);
  });

  it("fetches a fresh snapshot when the answer carries none", async () => {
    const snapshot = appSnapshot("revoked");
    const onSnapshot = vi.fn();
    vi.mocked(revokeDevice).mockResolvedValue(answer());
    vi.mocked(getAppSnapshot).mockResolvedValue(snapshot);
    await expect(revokeDeviceAction(context({ onSnapshot }))).resolves.toMatchObject({ ok: true });
    expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(snapshot);
  });

  it("keeps a committed revocation a success, and says in a notice that the refresh fell short", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(answer());
    vi.mocked(getAppSnapshot).mockRejectedValue({ code: "backend_unavailable" });
    const result = await revokeDeviceAction(context());
    expect(result.ok).toBe(true);
    const notices = Object.values(feedbackStore.getState().notices);
    expect(notices.map((notice) => notice.message)).toEqual(["device-revoke-committed-degraded"]);
  });

  it("adds an account notice when the network refresh failed", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(
      answer({ snapshot: appSnapshot("revoked"), networkRefreshFailed: true }),
    );
    await revokeDeviceAction(context());
    const notices = Object.values(feedbackStore.getState().notices);
    expect(notices.map((notice) => notice.message)).toEqual(["device-network-refresh-degraded"]);
    expect(notices[0]?.policy.durability).toBe("transient");
  });

  it("refuses an answer for another device without touching the app", async () => {
    const onSnapshot = vi.fn();
    vi.mocked(revokeDevice).mockResolvedValue(
      answer({ deviceGeneration: 3, snapshot: appSnapshot("revoked") }),
    );
    await expect(revokeDeviceAction(context({ onSnapshot }))).resolves.toEqual({
      ok: false,
      message: enCatalog.devices.error("device_response_target_mismatch"),
    });
    expect(onSnapshot).not.toHaveBeenCalled();
  });

  it("reports the backend's refusal in plain words", async () => {
    vi.mocked(revokeDevice).mockRejectedValue({ code: "device_generation_not_active" });
    await expect(revokeDeviceAction(context())).resolves.toEqual({
      ok: false,
      message: "This device is no longer active.",
    });
    await expect(revokeDeviceAction(context({ text: trCatalog.devices }))).resolves.toEqual({
      ok: false,
      message: trCatalog.devices.error("device_generation_not_active"),
    });
  });

  it("keeps the revocation and names why its message cleanup did not run", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(answer({ snapshot: appSnapshot("revoked") }));
    vi.mocked(deleteDeviceMessages).mockRejectedValue({ code: "device_cleanup_not_removed" });
    const cleanup: DeviceCleanupChoice = { windowMs: 86_400_000, deleted: null, error: null };
    await expect(revokeDeviceAction(context({ cleanup }))).resolves.toMatchObject({ ok: true });
    expect(cleanup).toEqual({ windowMs: 86_400_000, deleted: null, error: "device_cleanup_not_removed" });
    expect(enCatalog.devices.error("device_cleanup_not_removed")).toBe(
      "This device isn't marked as removed yet. Retry once the removal finishes.",
    );
    expect(trCatalog.devices.error("device_cleanup_not_removed")).toContain("kaldırılmış görünmüyor");
  });
});

describe("the interface sound of a revoked device", () => {
  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("is heard as a deletion once the backend has revoked the device", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(answer({ snapshot: appSnapshot("revoked") }));
    await expect(revokeDeviceAction(context())).resolves.toMatchObject({ ok: true });
    expect(vi.mocked(uiSound).mock.calls).toEqual([["deleted"]]);
  });

  it("is heard for a revocation whose refresh fell short too, and silent for a refusal", async () => {
    vi.mocked(revokeDevice).mockResolvedValue(answer({ snapshot: null, viewRefreshDegraded: true }));
    vi.mocked(getAppSnapshot).mockRejectedValue(new Error("offline"));
    await expect(revokeDeviceAction(context())).resolves.toMatchObject({ ok: true });
    expect(vi.mocked(uiSound).mock.calls).toEqual([["deleted"]]);

    vi.mocked(uiSound).mockClear();
    vi.mocked(revokeDevice).mockRejectedValue({ code: "device_revoke_failed" });
    await expect(revokeDeviceAction(context())).resolves.toMatchObject({ ok: false });
    vi.mocked(revokeDevice).mockResolvedValue(answer({ deviceId: "another-device" }));
    await expect(revokeDeviceAction(context())).resolves.toMatchObject({ ok: false });
    expect(uiSound).not.toHaveBeenCalled();
  });
});
