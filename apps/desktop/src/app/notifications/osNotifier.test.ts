import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { showSystemNotification } from "../../bridge/notificationBridge";
import { trCatalog } from "../../i18n/catalogs/tr";
import { encodeNoticeTarget } from "./noticeTarget";
import { directNotice } from "./notificationText";
import { createOsNotifier, type NotificationApi } from "./osNotifier";

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(),
  requestPermission: vi.fn(),
}));

vi.mock("../../bridge/notificationBridge", () => ({
  showSystemNotification: vi.fn(),
}));

async function flush() {
  for (let index = 0; index < 8; index += 1) await Promise.resolve();
}

function fakeApi(overrides: Partial<NotificationApi> = {}): NotificationApi {
  return {
    isPermissionGranted: vi.fn(() => Promise.resolve(true)),
    requestPermission: vi.fn(() => Promise.resolve("granted")),
    sendNotification: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
}

const notice = { title: "Atlas", body: "hello" };
const words = { noticeOne: "New message", noticeMany: "{count} new messages" };
/** The locked app's notice body every request carries (H6), English until the lock owner sets it. */
const APP_LOCKED = "You have new activity. Unlock Yappers to see it.";

describe("the system notifier", () => {
  it("sends the reader's two locked-chat words with a plain direct notice", async () => {
    const api = fakeApi();
    const turkish = { noticeOne: "Yeni mesaj", noticeMany: "{count} yeni mesaj" };
    const notice = directNotice(trCatalog.notifications.toast, {
      sender: "Elif",
      text: "gizli metin",
      showContent: true,
    });
    createOsNotifier(() => turkish, api).show(notice);
    await flush();
    expect(api.sendNotification).toHaveBeenCalledWith(
      expect.objectContaining({ copy: { ...turkish, appLocked: APP_LOCKED } }),
    );
  });

  it("sends the title and the body, and no target for a notice that names none", async () => {
    const api = fakeApi();
    createOsNotifier(() => words, api).show(notice);
    await flush();
    expect(api.sendNotification).toHaveBeenCalledWith({
      title: "Atlas",
      body: "hello",
      target: null,
      copy: { ...words, appLocked: APP_LOCKED },
    });
  });

  it("sends the conversation a notice names as the target a click gives back", async () => {
    const api = fakeApi();
    const notifier = createOsNotifier(() => words, api);
    notifier.show({ ...notice, target: { kind: "direct", peerAccountId: "peer-1" } });
    notifier.show({
      ...notice,
      target: { kind: "channel", spaceId: "space-1", channelId: "channel-1" },
    });
    await flush();
    expect(api.sendNotification).toHaveBeenNthCalledWith(1, {
      title: "Atlas",
      body: "hello",
      target: encodeNoticeTarget({ kind: "direct", peerAccountId: "peer-1" }),
      copy: { ...words, appLocked: APP_LOCKED },
    });
    expect(api.sendNotification).toHaveBeenNthCalledWith(2, {
      title: "Atlas",
      body: "hello",
      target: encodeNoticeTarget({ kind: "channel", spaceId: "space-1", channelId: "channel-1" }),
      copy: { ...words, appLocked: APP_LOCKED },
    });
  });

  it("checks the permission once and keeps a yes", async () => {
    const api = fakeApi();
    const notifier = createOsNotifier(() => words, api);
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
    createOsNotifier(() => words, api).show(notice);
    await flush();
    expect(api.requestPermission).toHaveBeenCalledTimes(1);
    expect(api.sendNotification).toHaveBeenCalledTimes(1);
  });

  it("sends nothing when the permission is refused, and asks again next time", async () => {
    const api = fakeApi({
      isPermissionGranted: vi.fn(() => Promise.resolve(false)),
      requestPermission: vi.fn(() => Promise.resolve("denied")),
    });
    const notifier = createOsNotifier(() => words, api);
    notifier.show(notice);
    await flush();
    expect(api.sendNotification).not.toHaveBeenCalled();
    notifier.show(notice);
    await flush();
    expect(api.requestPermission).toHaveBeenCalledTimes(2);
  });

  it("does not throw where the native side is missing (the preview, the tests)", async () => {
    const api = fakeApi({
      isPermissionGranted: vi.fn(() => Promise.reject(new Error("no native side"))),
    });
    const notifier = createOsNotifier(() => words, api);
    expect(() => notifier.show(notice)).not.toThrow();
    await flush();
    expect(api.sendNotification).not.toHaveBeenCalled();
  });

  it("does not throw when sending fails, at once or later", async () => {
    const immediate = fakeApi({
      sendNotification: vi.fn(() => {
        throw new Error("refused");
      }),
    });
    createOsNotifier(() => words, immediate).show(notice);
    const later = fakeApi({ sendNotification: vi.fn(() => Promise.reject(new Error("refused"))) });
    createOsNotifier(() => words, later).show(notice);
    await flush();
    expect(immediate.sendNotification).toHaveBeenCalledTimes(1);
    expect(later.sendNotification).toHaveBeenCalledTimes(1);
  });
});

describe("the native functions", () => {
  beforeEach(() => {
    vi.mocked(isPermissionGranted).mockReset().mockResolvedValue(true);
    vi.mocked(requestPermission).mockReset().mockResolvedValue("granted");
    vi.mocked(showSystemNotification).mockReset().mockResolvedValue(undefined);
  });

  it("are what the default notifier calls", async () => {
    createOsNotifier(() => words).show({ ...notice, target: { kind: "person", accountId: "friend-1" } });
    await flush();
    expect(isPermissionGranted).toHaveBeenCalledTimes(1);
    expect(showSystemNotification).toHaveBeenCalledWith({
      title: "Atlas",
      body: "hello",
      target: encodeNoticeTarget({ kind: "person", accountId: "friend-1" }),
      copy: { ...words, appLocked: APP_LOCKED },
    });
  });
});
