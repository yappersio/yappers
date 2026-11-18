import { expect, it } from "vitest";
import { cameraIntentStep, cameraPage, fullRetryDelay } from "./callMediaModel";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";

it("requires local consent and consumes a request once, including failed capture", () => {
  const request = { callId: "activation:join", requested: true, ready: false, granted: true };
  const initial = cameraIntentStep(null, request, null);
  expect(initial.start).toBe(false);
  const ready = { ...request, ready: true };
  expect(cameraIntentStep(initial.intent, ready, null).intent?.consumed).toBe(false);
  const start = cameraIntentStep(initial.intent, ready, true);
  expect(start.start).toBe(true);
  expect(cameraIntentStep(start.intent, ready, true).start).toBe(false);
  expect(cameraIntentStep(initial.intent, { ...ready, granted: false }, true).start).toBe(false);
  expect(cameraIntentStep(initial.intent, ready, false).intent?.consumed).toBe(true);
  expect(cameraIntentStep(null, ready, true).start).toBe(false);
  expect(cameraIntentStep(initial.intent, ready, true, true).start).toBe(false);
  expect(cameraIntentStep(start.intent, null, true).intent).toBeNull();
});

it("asks a full sharer again after 15 s, doubling to a minute", () => {
  const delays = [null, 15_000, 30_000, 60_000].map(fullRetryDelay);
  expect(delays).toEqual([15_000, 30_000, 60_000, 60_000]);
});

it("pages only current authorized cameras in stable device order", () => {
  const streams = Array.from({ length: 6 }, (_, i) => ({
    sharer: { accountId: String(5 - i), deviceId: "device" },
    track: i === 0 ? "screen" : "camera", info: { generation: "1", sound: false, encodings: [] },
  })) as AnnouncedStream[];
  const peers = streams.slice(0, 5).map(s => s.sharer);
  const first = cameraPage(streams, peers, 2, 0);
  expect(first.streams.map(s => s.sharer.accountId)).toEqual(["1", "2"]);
  const last = cameraPage(streams, peers, 2, 20);
  expect(last.page).toBe(1);
  expect(last.streams.map(s => s.sharer.accountId)).toEqual(["3", "4"]);
  expect(cameraPage(streams, [], 4, -1)).toEqual({ streams: [], page: 0, pages: 1 });
});

it("spreads a full all-camera call so no sharer is asked by more than four viewers", () => {
  const peers = Array.from({ length: 6 }, (_, i) => ({ accountId: String(i), deviceId: "d" }));
  const streams = peers.map(sharer => ({ sharer, track: "camera", info: { generation: "1", sound: false, encodings: [] } }));
  const asked = new Map<string, number>();
  for (const self of peers) {
    const others = peers.filter(peer => peer !== self);
    const page = cameraPage(streams as AnnouncedStream[], others, 4, 0, [], self);
    for (const { sharer } of page.streams) {
      asked.set(sharer.accountId, (asked.get(sharer.accountId) ?? 0) + 1);
    }
  }
  expect(asked.size).toBe(6);
  expect(Math.max(...asked.values())).toBeLessThanOrEqual(4);
});

it("pages signed camera hints before stream info exists without inventing stream metadata", () => {
  const peers = Array.from({ length: 5 }, (_, i) => ({ accountId: String(i), deviceId: "d" }));
  const page = cameraPage([], peers, 2, 1, peers);
  expect(page.pages).toBe(3);
  expect(page.streams.map(s => s.sharer.accountId)).toEqual(["2", "3"]);
  expect(page.streams.every(s => s.generation === null)).toBe(true);
  expect(cameraPage([], peers.slice(0, 1), 4, 0, peers).streams).toHaveLength(1);
});

it("camera hints project presence DTOs to the exact media peer boundary", () => {
  const hint = { accountId: "account", deviceId: "device", video: true, muted: false };
  const selected = cameraPage([], [hint], 4, 0, [hint]);
  expect(selected.streams[0]?.sharer).toEqual({ accountId: "account", deviceId: "device" });
});
