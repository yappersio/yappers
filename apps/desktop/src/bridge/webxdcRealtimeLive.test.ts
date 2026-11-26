import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { WEBXDC_REALTIME_EVENT, listenWebxdcRealtime, type WebxdcRealtimeChange } from "./webxdcBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

type Handler = (event: { payload: unknown }) => void;

/** Subscribes the way the runner chrome does and returns the host's event hand-off. */
async function subscribe(changes: WebxdcRealtimeChange[]): Promise<Handler> {
  let handler: Handler | null = null;
  vi.mocked(listen).mockImplementationOnce(async (event, callback) => {
    expect(event).toBe(WEBXDC_REALTIME_EVENT);
    handler = callback as unknown as Handler;
    return () => undefined;
  });
  await listenWebxdcRealtime((change) => changes.push(change));
  if (handler === null) throw new Error("the chrome never subscribed");
  return handler;
}

describe("the Live mark of a group or Space text channel Yapp", () => {
  beforeEach(() => vi.mocked(listen).mockReset());

  it("follows the channel carrier's start and end like any other", async () => {
    const instance = "c".repeat(32);
    const changes: WebxdcRealtimeChange[] = [];
    const emit = await subscribe(changes);
    // A channel Yapp's live session starts and ends with the same event a DM or an app room
    // sends: the chrome shows "Live", then takes it down.
    emit({ payload: { instance, live: true, refused: null } });
    emit({ payload: { instance, live: false, refused: null } });
    expect(changes).toEqual([
      { instance, live: true, refused: null },
      { instance, live: false, refused: null },
    ]);
  });

  it("never shows a refusal a channel no longer has", async () => {
    const instance = "c".repeat(32);
    const changes: WebxdcRealtimeChange[] = [];
    const emit = await subscribe(changes);
    // A channel's live session is never full or busy, and "unsupported" is gone: such an
    // event is malformed and the chrome keeps what it shows.
    emit({ payload: { instance, live: false, refused: "unsupported" } });
    expect(changes).toEqual([]);
  });
});
