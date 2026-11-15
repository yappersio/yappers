import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  followNotificationClicks,
  NOTIFICATION_CLICKED_EVENT,
  showSystemNotification,
} from "./notificationBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const copy = { noticeOne: "New message", noticeMany: "{count} new messages" };

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

async function flush() {
  for (let index = 0; index < 4; index += 1) await Promise.resolve();
}

/** Registers a fake event source; `deliver` sends the handler an event with this payload. */
function fakeEvents() {
  const unlisten = vi.fn();
  let handler: ((event: { payload: unknown }) => void) | undefined;
  vi.mocked(listen).mockImplementation((_name, registered) => {
    handler = registered as (event: { payload: unknown }) => void;
    return Promise.resolve(unlisten);
  });
  return {
    unlisten,
    deliver: (payload: unknown) => handler?.({ payload }),
  };
}

describe("showSystemNotification", () => {
  it("passes the words and the target to the desktop's command, and nothing else", async () => {
    vi.mocked(invoke).mockResolvedValue(undefined);
    await showSystemNotification({ title: "Atlas", body: "hello", target: '{"kind":"direct"}', copy });
    expect(invoke).toHaveBeenCalledExactlyOnceWith("show_system_notification", {
      title: "Atlas",
      body: "hello",
      target: '{"kind":"direct"}',
      copy,
    });
  });

  it("passes no target for a notification that opens nothing", async () => {
    vi.mocked(invoke).mockResolvedValue(undefined);
    await showSystemNotification({ title: "Yappers", body: "New activity", target: null, copy });
    expect(invoke).toHaveBeenCalledWith("show_system_notification", {
      title: "Yappers",
      body: "New activity",
      target: null,
      copy,
    });
  });

  it("passes the reader's locked-chat words with a notice", async () => {
    vi.mocked(invoke).mockResolvedValue(undefined);
    const turkish = { noticeOne: "Yeni mesaj", noticeMany: "{count} yeni mesaj" };
    await showSystemNotification({ title: "Elif", body: "Merhaba", target: null, copy: turkish });
    expect(invoke).toHaveBeenCalledExactlyOnceWith("show_system_notification", {
      title: "Elif",
      body: "Merhaba",
      target: null,
      copy: turkish,
    });
  });

  it("rejects when the desktop refuses the call, for the caller to ignore", async () => {
    vi.mocked(invoke).mockRejectedValue(new Error("no native side"));
    await expect(
      showSystemNotification({ title: "a", body: "b", target: null, copy }),
    ).rejects.toThrow("no native side");
  });
});

describe("followNotificationClicks", () => {
  it("listens for the desktop's click event and hands over each target text", async () => {
    const events = fakeEvents();
    const onClick = vi.fn();

    followNotificationClicks(onClick);
    await flush();

    expect(listen).toHaveBeenCalledWith(NOTIFICATION_CLICKED_EVENT, expect.any(Function));
    expect(NOTIFICATION_CLICKED_EVENT).toBe("notification-clicked");
    events.deliver('{"kind":"person","accountId":"a1"}');
    events.deliver('{"kind":"direct","peerAccountId":"a2"}');
    expect(onClick).toHaveBeenCalledTimes(2);
    expect(onClick).toHaveBeenNthCalledWith(1, '{"kind":"person","accountId":"a1"}');
    expect(onClick).toHaveBeenNthCalledWith(2, '{"kind":"direct","peerAccountId":"a2"}');
  });

  it("ignores an event whose payload is not text", async () => {
    const events = fakeEvents();
    const onClick = vi.fn();
    followNotificationClicks(onClick);
    await flush();

    for (const payload of [null, undefined, 7, { kind: "direct" }, ["x"]]) events.deliver(payload);

    expect(onClick).not.toHaveBeenCalled();
  });

  it("stops listening when stopped, and hears nothing after", async () => {
    const events = fakeEvents();
    const onClick = vi.fn();
    const stop = followNotificationClicks(onClick);
    await flush();

    stop();
    events.deliver('{"kind":"person","accountId":"a1"}');

    expect(events.unlisten).toHaveBeenCalledTimes(1);
    expect(onClick).not.toHaveBeenCalled();
  });

  it("stops the listener that was still being registered when it was stopped", async () => {
    const events = fakeEvents();
    const stop = followNotificationClicks(vi.fn());

    stop();
    await flush();

    expect(events.unlisten).toHaveBeenCalledTimes(1);
  });

  it("does not throw where there is no native side (the preview, the tests)", async () => {
    vi.mocked(listen).mockRejectedValue(new Error("no native side"));
    const onClick = vi.fn();

    const stop = followNotificationClicks(onClick);
    await flush();

    expect(() => stop()).not.toThrow();
    expect(onClick).not.toHaveBeenCalled();
  });
});
