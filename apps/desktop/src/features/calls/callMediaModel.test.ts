import type { ReactNode } from "react";
import type { CallMediaCameraPage } from "./CallMediaViews";
import { expect, expectTypeOf, it } from "vitest";
import { cameraIntentStep, cameraPage } from "./callMediaModel";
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

it("pages only current authorized cameras in stable device order", () => {
  const streams = Array.from({ length: 6 }, (_, i) => ({
    sharer: { accountId: String(5 - i), deviceId: "device" },
    info: { source: i === 0 ? "screen" : "camera", generation: "1" },
  })) as AnnouncedStream[];
  const peers = streams.slice(0, 5).map(s => s.sharer);
  const first = cameraPage(streams, peers, 2, 0);
  expect(first.streams.map(s => s.sharer.accountId)).toEqual(["1", "2"]);
  const last = cameraPage(streams, peers, 2, 20);
  expect(last.page).toBe(1);
  expect(last.streams.map(s => s.sharer.accountId)).toEqual(["3", "4"]);
  expect(cameraPage(streams, [], 4, -1)).toEqual({ streams: [], page: 0, pages: 1 });
});

it("requires the host's Space/phone layout instead of supplying a competing grid", () => {
  type Props = Parameters<typeof CallMediaCameraPage>[0];
  expectTypeOf<Props["layout"]>().toEqualTypeOf<(tiles: ReactNode) => ReactNode>();
});
