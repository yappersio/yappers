import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { holdVoicePresence, refreshVoicePresence, voicePresenceOf } from "./voicePresenceStore";
import { scopedVoiceStore } from "./scopedVoiceStore";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const document = {
  visibilityState: "visible",
  addEventListener: vi.fn(),
  removeEventListener: vi.fn(),
};
let resolvers: Array<(value: unknown) => void> = [];

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("document", document);
  resolvers = [];
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((resolve) => {
        resolvers.push(resolve);
      }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const space = "a".repeat(64), channel = "c".repeat(64), peer = "b".repeat(64);
const answer = (rttMs: number) => ({
  members: [{ accountId: peer, online: true, lastSeenMs: null, link: { path: "direct", rttMs } }],
  sharing: true,
});
function deferred() {
  let resolve!: (value: unknown) => void;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}
// Enough microtask turns for an answer to pass the bridge's validation and land.
const settle = async () => {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
};

it("asks once per call at a time, and once more after a change during a request", async () => {
  const release = holdVoicePresence(space, channel);
  refreshVoicePresence(space, channel);
  refreshVoicePresence(space, channel);
  refreshVoicePresence(space, channel);
  expect(invoke).toHaveBeenCalledTimes(1);
  // Only the call's own people, never the whole Space.
  expect(invoke).toHaveBeenCalledWith("scoped_space_presence", {
    spaceId: space,
    channelId: channel,
  });
  resolvers[0]?.(answer(20));
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
  expect(voicePresenceOf(space, channel).links.get(peer)?.rttMs).toBe(20);
  resolvers[1]?.(answer(30));
  await vi.waitFor(() => expect(voicePresenceOf(space, channel).links.get(peer)?.rttMs).toBe(30));
  release();
});

it("keeps each call's answer when requests for two calls overlap", async () => {
  const other = "9".repeat(64);
  const releaseA = holdVoicePresence(space, channel);
  const releaseB = holdVoicePresence(other, channel);
  refreshVoicePresence(space, channel);
  refreshVoicePresence(other, channel);
  resolvers[1]?.(answer(50));
  resolvers[0]?.(answer(10));
  await vi.waitFor(() => expect(voicePresenceOf(space, channel).links.get(peer)?.rttMs).toBe(10));
  expect(voicePresenceOf(other, channel).links.get(peer)?.rttMs).toBe(50);
  releaseA();
  releaseB();
});

it("refreshes every 15 s while held and visible, never while hidden, and stops when released", async () => {
  const release = holdVoicePresence(space, channel);
  vi.advanceTimersByTime(15_000);
  expect(invoke).toHaveBeenCalledTimes(1);
  resolvers[0]?.(answer(12));
  await vi.waitFor(() => expect(voicePresenceOf(space, channel).links.size).toBe(1));
  document.visibilityState = "hidden";
  vi.advanceTimersByTime(15_000);
  expect(invoke).toHaveBeenCalledTimes(1);
  document.visibilityState = "visible";
  release();
  expect(voicePresenceOf(space, channel).links.size).toBe(0);
  vi.advanceTimersByTime(60_000);
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("drops an answer that lands after the call was released", async () => {
  const release = holdVoicePresence(space, channel);
  refreshVoicePresence(space, channel);
  release();
  resolvers[0]?.(answer(99));
  await settle();
  expect(voicePresenceOf(space, channel).links.size).toBe(0);
});

it("rejects presence from a released holder after immediate rejoin", async () => {
  const old = deferred(), fresh = deferred();
  vi.mocked(invoke).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
  const release = holdVoicePresence(space, channel);
  refreshVoicePresence(space, channel);
  release();
  const leave = holdVoicePresence(space, channel);
  try {
    refreshVoicePresence(space, channel);
    old.resolve(answer(99));
    await settle();
    const staleLinks = voicePresenceOf(space, channel).links.size;
    fresh.resolve(answer(10));
    await settle();
    expect(staleLinks).toBe(0);
    expect(voicePresenceOf(space, channel).links.get(peer)?.rttMs).toBe(10);
  } finally { leave(); }
});

it("rejects presence across same-account voice activation", async () => {
  const old = deferred();
  vi.mocked(invoke).mockReturnValueOnce(old.promise);
  const leave = holdVoicePresence(space, channel);
  try {
    refreshVoicePresence(space, channel);
    const state = scopedVoiceStore.getState();
    state.activateAccount(state.accountId ?? "a", state.shortcut);
    old.resolve(answer(99));
    await settle();
    expect(voicePresenceOf(space, channel).links.size).toBe(0);
  } finally { leave(); }
});
