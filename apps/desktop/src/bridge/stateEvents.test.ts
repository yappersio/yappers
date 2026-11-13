import { listen } from "@tauri-apps/api/event";
import { afterEach, expect, it, vi } from "vitest";

import {
  fullFromElsewhere,
  listenForInvalidations,
  parseInvalidation,
  type AppInvalidatedEvent,
} from "./stateEvents";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
afterEach(() => { vi.resetAllMocks(); });

const event: AppInvalidatedEvent = {
  revision: 3, accountId: null, sessionId: 1, full: false, fullCause: null, scopes: [{ kind: "activity" }],
};

function nativeListener() {
  let deliver!: (payload: unknown) => void;
  const stop = vi.fn();
  vi.mocked(listen).mockImplementation(async (_name, callback) => {
    deliver = (payload) => callback({ payload, event: "app-state-changed", id: 1 });
    return stop;
  });
  return { deliver: (payload: unknown) => deliver(payload), stop };
}

it("serves every subscriber from one native listener and stops it with the last one", async () => {
  const native = nativeListener();
  const first = vi.fn(), second = vi.fn();
  const stopFirst = await listenForInvalidations(first);
  const stopSecond = await listenForInvalidations(second);
  expect(listen).toHaveBeenCalledOnce();
  native.deliver(event);
  expect(first).toHaveBeenCalledExactlyOnceWith(event);
  expect(second).toHaveBeenCalledExactlyOnceWith(event);
  // Both subscribers see the one parsed event.
  expect(first.mock.calls[0][0]).toBe(second.mock.calls[0][0]);
  stopFirst();
  expect(native.stop).not.toHaveBeenCalled();
  native.deliver(event);
  expect(first).toHaveBeenCalledOnce();
  expect(second).toHaveBeenCalledTimes(2);
  stopSecond();
  stopSecond();
  expect(native.stop).toHaveBeenCalledOnce();
});

it("listens again after everyone left, and a throwing subscriber keeps the event from no one", async () => {
  const native = nativeListener();
  const failure = new Error("subscriber failed");
  const thrown = vi.fn();
  const restore = globalThis.queueMicrotask;
  globalThis.queueMicrotask = (task) => restore(() => { try { task(); } catch (error) { thrown(error); } });
  try {
    const later = vi.fn();
    const stopThrowing = await listenForInvalidations(() => { throw failure; });
    const stopLater = await listenForInvalidations(later);
    expect(listen).toHaveBeenCalledOnce();
    native.deliver(event);
    expect(later).toHaveBeenCalledOnce();
    await Promise.resolve();
    expect(thrown).toHaveBeenCalledWith(failure);
    stopThrowing();
    stopLater();
    expect(native.stop).toHaveBeenCalledOnce();
    const again = await listenForInvalidations(later);
    expect(listen).toHaveBeenCalledTimes(2);
    again();
  } finally {
    globalThis.queueMicrotask = restore;
  }
});

it("parses the B4 Space scopes and keeps a named member batch", () => {
  const spaceId = "a".repeat(64);
  const accountIds = ["b".repeat(64), "c".repeat(64)];
  const parsed = parseInvalidation({
    ...event,
    scopes: [
      { kind: "spaceMembers", spaceId, accountIds },
      { kind: "spaceRoles", spaceId },
      { kind: "spaceChannels", spaceId },
      { kind: "spaceModeration", spaceId },
    ],
  });
  expect(parsed.scopes).toEqual([
    { kind: "spaceMembers", spaceId, accountIds },
    { kind: "spaceRoles", spaceId },
    { kind: "spaceChannels", spaceId },
    { kind: "spaceModeration", spaceId },
  ]);
  expect(parseInvalidation({
    ...event,
    scopes: [{ kind: "spaceMembers", spaceId, accountIds: null }],
  }).scopes).toEqual([{ kind: "spaceMembers", spaceId, accountIds: null }]);
});

it("tells a command's full event from one that may carry news from elsewhere", () => {
  expect(fullFromElsewhere({ ...event, full: true, fullCause: "command" })).toBe(false);
  expect(fullFromElsewhere({ ...event, full: true, fullCause: "lag" })).toBe(true);
  expect(fullFromElsewhere({ ...event, full: true, fullCause: "overflow" })).toBe(true);
  expect(fullFromElsewhere(event)).toBe(false);
});
