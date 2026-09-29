import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { createOsNotifier, type NotificationApi } from "./osNotifier";

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(),
  requestPermission: vi.fn(),
  sendNotification: vi.fn(),
}));

async function flush() {
  for (let index = 0; index < 8; index += 1) await Promise.resolve();
}

function fakeApi(overrides: Partial<NotificationApi> = {}): NotificationApi {
  return {
    isPermissionGranted: vi.fn(() => Promise.resolve(true)),
    requestPermission: vi.fn(() => Promise.resolve("granted")),
    sendNotification: vi.fn(),
    ...overrides,
  };
}

const notice = { title: "Atlas", body: "hello" };

describe("the system notifier", () => {
  it("sends a notification with the title and the body, nothing else", async () => {
    const api = fakeApi();
    createOsNotifier(api).show(notice);
    await flush();
    expect(api.sendNotification).toHaveBeenCalledWith({ title: "Atlas", body: "hello" });
  });

  it("checks the permission once and keeps a yes", async () => {
    const api = fakeApi();
    const notifier = createOsNotifier(api);
    notifier.show(notice);
    notifier.show(notice);
    await flush();
    notifier.show(notice);
    await flush();
    expect(api.isPermissionGranted).toHaveBeenCalledTimes(1);
    expect(api.sendNotification).toHaveBeenCalledTimes(3);
  });

  it("asks for the permission when it is not granted, and sends once it is", async () => {
    const api = fakeApi({ isPermissionGranted: vi.fn(() => Promise.resolve(false)) });
    createOsNotifier(api).show(notice);
    await flush();
    expect(api.requestPermission).toHaveBeenCalledTimes(1);
    expect(api.sendNotification).toHaveBeenCalledTimes(1);
  });

  it("sends nothing when the permission is refused, and asks again next time", async () => {
    const api = fakeApi({
      isPermissionGranted: vi.fn(() => Promise.resolve(false)),
      requestPermission: vi.fn(() => Promise.resolve("denied")),
    });
    const notifier = createOsNotifier(api);
    notifier.show(notice);
    await flush();
    expect(api.sendNotification).not.toHaveBeenCalled();
    notifier.show(notice);
    await flush();
    expect(api.requestPermission).toHaveBeenCalledTimes(2);
  });

  it("does not throw where the plugin is missing (the preview, the tests)", async () => {
    const api = fakeApi({
      isPermissionGranted: vi.fn(() => Promise.reject(new Error("no native side"))),
    });
    const notifier = createOsNotifier(api);
    expect(() => notifier.show(notice)).not.toThrow();
    await flush();
    expect(api.sendNotification).not.toHaveBeenCalled();
  });

  it("does not throw when sending fails", async () => {
    const api = fakeApi({
      sendNotification: vi.fn(() => {
        throw new Error("refused");
      }),
    });
    createOsNotifier(api).show(notice);
    await flush();
    expect(api.sendNotification).toHaveBeenCalledTimes(1);
  });
});

describe("the plugin functions", () => {
  beforeEach(() => {
    vi.mocked(isPermissionGranted).mockReset().mockResolvedValue(true);
    vi.mocked(requestPermission).mockReset().mockResolvedValue("granted");
    vi.mocked(sendNotification).mockReset();
  });

  it("are what the default notifier calls", async () => {
    createOsNotifier().show(notice);
    await flush();
    expect(isPermissionGranted).toHaveBeenCalledTimes(1);
    expect(sendNotification).toHaveBeenCalledWith({ title: "Atlas", body: "hello" });
  });
});
