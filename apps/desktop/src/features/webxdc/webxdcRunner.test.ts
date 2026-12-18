import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { scopedChannelMessagesAround } from "../../bridge/scopedMessagesBridge";
import { webxdcClose, webxdcOpen, webxdcReclaim } from "../../bridge/webxdcBridge";
import { dmTransferKey, dmTransfers } from "../messages/dmAttachmentStore";
import { cancelScopedAttachmentFetch, downloadScopedAttachment } from "../scopedSpaces/scopedAttachmentReceiveActions";
import { closeIfShowing, openRunner, reclaimYapp } from "./webxdcRunner";
import { activateWebxdcAccount, dismissBubble, liveYappSessions, MAX_LIVE_MOBILE_YAPPS, minimizeYapp, requestWebxdcOpen, resumeYapp, retryWebxdcOpen, startWebxdcRunner, webxdcStore, type WebxdcRunner } from "./webxdcStore";

vi.mock("../../bridge/downloadsBridge", () => ({ attachmentDownloadProgress: vi.fn() }));
vi.mock("../../bridge/scopedMessagesBridge", () => ({ scopedChannelMessagesAround: vi.fn() }));
vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()),
  webxdcChannelInstance: vi.fn(), webxdcClose: vi.fn(), webxdcOpen: vi.fn(), webxdcReclaim: vi.fn(),
}));
vi.mock("../scopedSpaces/scopedAttachmentReceiveActions", () => ({
  downloadScopedAttachment: vi.fn(), cancelScopedAttachmentFetch: vi.fn(),
}));

const accountId = "a".repeat(64);
const roomId = "b".repeat(64);
const channelId = "c".repeat(64);
const operationId = "d".repeat(64);
const origin = "e".repeat(64);
const file = { fileName: "checklist.xdc", mediaType: "application/zip", plaintextBytes: 100 };
const app = {
  instance: "1".repeat(32), createdBy: accountId, manifestName: "Checklist", iconHash: null,
  bundleHash: "f".repeat(64), bundleFileName: file.fileName, bundleBytes: 100,
  lastSerial: 0, lastSeenSerial: 0, summary: null, needsNewer: false,
};
const runner: WebxdcRunner = {
  instance: { ...app, context: "group", roomId, channelId, operationId, bundleOriginId: origin },
  chat: { kind: "channel", roomId, channelId, name: "general" }, senderName: "Me", selfName: "Me",
  bundle: { ...file, originOperationId: origin, ciphertextBytes: 132, state: "not_downloaded" },
  phase: "opening", errorCode: null, attempt: 0,
};
const direct: WebxdcRunner = {
  ...runner,
  instance: { ...app, context: "dm", peerAccountId: roomId, deliveryId: "message", bundleContentId: origin },
  chat: { kind: "dm", peerAccountId: roomId, name: "Ada" },
  bundle: { ...file, contentId: origin, state: "not_downloaded", failure: null, fetchCancelId: null },
};
const rect = { x: 0, y: 0, width: 400, height: 300 };
const progress = vi.fn();
let controller: AbortController;
const start = (current = runner) => openRunner(current, rect, controller.signal, progress);

beforeEach(() => {
  vi.useFakeTimers();
  controller = new AbortController();
  webxdcStore.setState({ accountId, runner });
  vi.mocked(downloadScopedAttachment).mockResolvedValue({ ok: true, waiting: false });
  vi.mocked(attachmentDownloadProgress).mockResolvedValue([]);
});

afterEach(() => {
  controller.abort();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  dmTransfers.store.setState({ transfers: new Map() });
  vi.restoreAllMocks();
  vi.resetAllMocks();
  webxdcStore.setState({ accountId: null, runner: null, minimized: [] });
});

it("waits for the sending device and opens the same instance once the queued download completes", async () => {
  vi.mocked(downloadScopedAttachment).mockResolvedValue({ ok: true, waiting: true });
  vi.mocked(attachmentDownloadProgress).mockResolvedValue([
    { kind: "space", id: origin, receivedBytes: 33, totalBytes: 132 },
  ]);
  vi.mocked(scopedChannelMessagesAround).mockResolvedValue({
    messages: [{ createOperationId: operationId, content: {
      kind: "available", attachments: [{ ...runner.bundle, state: "available" }],
    } }], hasNewer: false, nextCursor: null, locked: false,
  } as Awaited<ReturnType<typeof scopedChannelMessagesAround>>);
  const opening = start();
  await vi.advanceTimersByTimeAsync(600);
  expect(downloadScopedAttachment).toHaveBeenCalledWith(roomId, channelId, operationId, origin, "manual", file);
  expect(progress).toHaveBeenCalledWith(expect.objectContaining({ waiting: true }));
  expect(progress).toHaveBeenCalledWith(expect.objectContaining({ fraction: 0.25 }));
  expect(webxdcOpen).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(2500);
  await opening;
  expect(scopedChannelMessagesAround).toHaveBeenCalledWith(roomId, channelId, operationId, 1);
  expect(webxdcOpen).toHaveBeenCalledExactlyOnceWith(app.instance, rect, "Me", app.bundleHash, "Me");
  expect(vi.getTimerCount()).toBe(0);
});

it("Try again fetches after a failed transfer, even for an optimistic available snapshot", async () => {
  const stale = { ...runner, bundle: { ...runner.bundle, state: "available" as const } };
  vi.mocked(webxdcOpen).mockRejectedValueOnce({ code: "webxdc_bundle_missing" });
  vi.mocked(downloadScopedAttachment).mockResolvedValueOnce({ ok: false, errorCode: "network_unavailable" });
  await expect(start(stale)).rejects.toMatchObject({ code: "network_unavailable" });
  webxdcStore.setState({ runner: { ...stale, phase: "failed", errorCode: "network_unavailable" } });
  retryWebxdcOpen();
  await vi.advanceTimersByTimeAsync(0);
  const retry = webxdcStore.getState().runner!;
  expect(retry.attempt).toBe(1);
  await start(retry);
  expect(downloadScopedAttachment).toHaveBeenCalledTimes(2);
  expect(webxdcOpen).toHaveBeenCalledTimes(2);
});

it("cancels the queued Space fetch and does not start a closed pane", async () => {
  vi.mocked(downloadScopedAttachment).mockResolvedValue({ ok: true, waiting: true });
  const result = expect(start()).rejects.toBeDefined();
  await vi.advanceTimersByTimeAsync(1);
  controller.abort();
  await result;
  expect(cancelScopedAttachmentFetch).toHaveBeenCalledWith(roomId, channelId, origin);
  expect(webxdcOpen).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});

it("never opens for a different account after downloading", async () => {
  vi.mocked(downloadScopedAttachment).mockImplementation(async () => {
    webxdcStore.setState({ accountId: "different" });
    return { ok: true, waiting: false };
  });
  await expect(start()).rejects.toMatchObject({ code: "account_switching" });
  expect(webxdcClose).not.toHaveBeenCalled();
  expect(webxdcOpen).not.toHaveBeenCalled();
});

it("does not treat a cancelled DM fetch as a completed download", async () => {
  vi.spyOn(dmTransfers, "download").mockResolvedValue({ kind: "cancelled" });
  await expect(start(direct)).rejects.toMatchObject({ code: "attachment_fetch_cancelled" });
  expect(webxdcOpen).not.toHaveBeenCalled();
});

it("follows an in-progress DM download to completion", async () => {
  vi.spyOn(dmTransfers, "download").mockResolvedValue({ kind: "running" });
  const key = dmTransferKey({ accountId, contentId: origin }, "manual", file);
  dmTransfers.store.setState({ transfers: new Map([[key, { kind: "downloading" }]]) });
  const opening = start(direct);
  await vi.advanceTimersByTimeAsync(1);
  expect(webxdcOpen).not.toHaveBeenCalled();
  dmTransfers.store.setState({ transfers: new Map([[key, { kind: "available" }]]) });
  await opening;
  expect(webxdcOpen).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it("stops progress immediately on Cancel even if the native fetch completes late", async () => {
  let finish!: () => void;
  vi.mocked(downloadScopedAttachment).mockImplementation(() => new Promise((resolve) => {
    finish = () => resolve({ ok: true, waiting: false });
  }));
  const result = expect(start()).rejects.toMatchObject({ code: "attachment_fetch_cancelled" });
  await vi.advanceTimersByTimeAsync(1);
  controller.abort();
  expect(vi.getTimerCount()).toBe(0);
  finish();
  await result;
  expect(webxdcOpen).not.toHaveBeenCalled();
});

it("keeps an already local Yapp usable without a network request", async () => {
  await start({ ...runner, bundle: { ...runner.bundle, state: "available" } });
  expect(downloadScopedAttachment).not.toHaveBeenCalled();
  expect(attachmentDownloadProgress).not.toHaveBeenCalled();
  expect(webxdcOpen).toHaveBeenCalledOnce();
});

it.each(["Android", "iPhone"])("keeps each %s session alive until its own bubble closes", async (userAgent) => {
  vi.stubGlobal("navigator", { userAgent });
  const first = { ...runner, phase: "open" as const };
  const second = { ...direct, phase: "open" as const, instance: { ...direct.instance, instance: "2".repeat(32) } };
  webxdcStore.setState({ runner: first });
  minimizeYapp();
  minimizeYapp();
  expect(webxdcStore.getState().minimized).toEqual([first]);
  await start({ ...second, bundle: { ...second.bundle, state: "available" } } as WebxdcRunner);
  expect(webxdcClose).not.toHaveBeenCalled();
  webxdcStore.setState({ runner: second });
  minimizeYapp();
  requestWebxdcOpen(first);
  expect(webxdcStore.getState().runner).toBe(first);
  expect(webxdcOpen).toHaveBeenCalledOnce();
  resumeYapp(second.instance.instance);
  expect(webxdcStore.getState().runner).toBe(second);
  expect(webxdcStore.getState().minimized).toEqual([first]);
  dismissBubble(first.instance.instance);
  expect(webxdcStore.getState().runner).toBe(second);
  expect(webxdcStore.getState().minimized).toEqual([]);
  minimizeYapp();
  activateWebxdcAccount(null);
  expect(webxdcStore.getState().minimized).toEqual([]);
});

it.each(["Android", "iPhone"])("caps %s live runners at two, reclaims the least recently used bubble and reopens it through the open path", async (userAgent) => {
  vi.stubGlobal("navigator", { userAgent });
  const first = { ...runner, phase: "open" as const, instance: { ...runner.instance, instance: "1".repeat(32) } };
  const second = { ...direct, phase: "open" as const, instance: { ...direct.instance, instance: "2".repeat(32) } };
  const third = { ...direct, phase: "open" as const, instance: { ...direct.instance, instance: "3".repeat(32) } };
  webxdcStore.setState({ runner: first, minimized: [] });
  minimizeYapp();
  webxdcStore.setState({ runner: second });
  minimizeYapp();
  expect(webxdcStore.getState().minimized).toEqual([first, second]);
  expect(MAX_LIVE_MOBILE_YAPPS).toBe(2);

  startWebxdcRunner(third);
  let state = webxdcStore.getState();
  expect(state.runner?.instance.instance).toBe(third.instance.instance);
  expect(state.minimized.find((item) => item.instance.instance === first.instance.instance)?.suspended).toBe(true);
  expect(state.minimized.find((item) => item.instance.instance === second.instance.instance)?.suspended).toBeUndefined();
  expect(liveYappSessions(state.runner, state.minimized).map((item) => item.instance.instance))
    .toEqual([second.instance.instance, third.instance.instance]);

  webxdcStore.setState({ runner: { ...state.runner!, phase: "open" } });
  resumeYapp(first.instance.instance);
  state = webxdcStore.getState();
  expect(state.runner).toMatchObject({
    instance: { instance: first.instance.instance },
    phase: "opening",
    errorCode: null,
    attempt: 0,
  });
  expect(state.runner?.suspended).toBeUndefined();
  expect(state.minimized.find((item) => item.instance.instance === second.instance.instance)?.suspended).toBe(true);
  expect(liveYappSessions(state.runner, state.minimized).map((item) => item.instance.instance))
    .toEqual([third.instance.instance, first.instance.instance]);

  const reopened = state.runner!;
  webxdcStore.setState({ runner: reopened });
  await start({ ...reopened, bundle: { ...reopened.bundle, state: "available" } } as WebxdcRunner);
  expect(webxdcOpen).toHaveBeenCalledWith(first.instance.instance, rect, "Me", app.bundleHash, "Me");
});

it("waits for a pending close before opening a new mobile runner and drops it on cancellation afterwards", async () => {
  vi.stubGlobal("navigator", { userAgent: "Android" });
  let finishClose!: (status: Awaited<ReturnType<typeof webxdcClose>>) => void;
  vi.mocked(webxdcClose).mockImplementationOnce(
    () => new Promise((resolve) => { finishClose = resolve; }),
  );
  const closing = closeIfShowing("9".repeat(32));
  const available = { ...runner, bundle: { ...runner.bundle, state: "available" as const } };
  const opening = start(available);
  await vi.advanceTimersByTimeAsync(0);
  expect(webxdcOpen).not.toHaveBeenCalled();

  finishClose({} as Awaited<ReturnType<typeof webxdcClose>>);
  await closing;
  await opening;
  expect(webxdcOpen).toHaveBeenCalledExactlyOnceWith(app.instance, rect, "Me", app.bundleHash, "Me");
});

it("rejects a mobile open cancelled or swapped account while a close is pending", async () => {
  vi.stubGlobal("navigator", { userAgent: "Android" });
  let finishClose!: (status: Awaited<ReturnType<typeof webxdcClose>>) => void;
  vi.mocked(webxdcClose).mockImplementationOnce(
    () => new Promise((resolve) => { finishClose = resolve; }),
  );
  const closing = closeIfShowing("9".repeat(32));
  const available = { ...runner, bundle: { ...runner.bundle, state: "available" as const } };
  const cancelled = start(available);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  await expect(cancelled).rejects.toMatchObject({ code: "attachment_fetch_cancelled" });
  expect(webxdcOpen).not.toHaveBeenCalled();
  finishClose({} as Awaited<ReturnType<typeof webxdcClose>>);
  await closing;

  let finishCloseAgain!: (status: Awaited<ReturnType<typeof webxdcClose>>) => void;
  vi.mocked(webxdcClose).mockImplementationOnce(
    () => new Promise((resolve) => { finishCloseAgain = resolve; }),
  );
  const closingAgain = closeIfShowing("8".repeat(32));
  controller = new AbortController();
  const swapped = openRunner(available, rect, controller.signal, progress);
  await vi.advanceTimersByTimeAsync(0);
  webxdcStore.setState({ accountId: "different" });
  finishCloseAgain({} as Awaited<ReturnType<typeof webxdcClose>>);
  await closingAgain;
  await expect(swapped).rejects.toMatchObject({ code: "account_switching" });
  expect(webxdcOpen).not.toHaveBeenCalled();
});

it("waits for a suspended runner's pending reclaim before resuming it", async () => {
  vi.stubGlobal("navigator", { userAgent: "iPhone" });
  const suspended = { ...runner, phase: "open" as const, suspended: true };
  webxdcStore.setState({ accountId, minimized: [suspended], runner: null });
  let finishReclaim!: (status: Awaited<ReturnType<typeof webxdcReclaim>>) => void;
  vi.mocked(webxdcReclaim).mockImplementationOnce(
    () => new Promise((resolve) => { finishReclaim = resolve; }),
  );
  const reclaiming = reclaimYapp(runner.instance.instance);
  resumeYapp(runner.instance.instance);
  const reopened = webxdcStore.getState().runner!;
  expect(reopened.phase).toBe("opening");
  const opening = start({ ...reopened, bundle: { ...reopened.bundle, state: "available" } } as WebxdcRunner);
  await vi.advanceTimersByTimeAsync(0);
  expect(webxdcOpen).not.toHaveBeenCalled();

  finishReclaim({ storageError: false } as Awaited<ReturnType<typeof webxdcReclaim>>);
  await reclaiming;
  await opening;
  expect(webxdcOpen).toHaveBeenCalledExactlyOnceWith(app.instance, rect, "Me", app.bundleHash, "Me");
});

it("logs a refused reclaim and restores the bubble, and logs a save error without reopening", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const suspended = { ...runner, phase: "open" as const, suspended: true };
  webxdcStore.setState({ accountId, minimized: [suspended], runner: null });
  vi.mocked(webxdcReclaim).mockResolvedValueOnce({ storageError: false } as Awaited<ReturnType<typeof webxdcReclaim>>);
  await reclaimYapp(runner.instance.instance);
  expect(webxdcReclaim).toHaveBeenCalledWith(runner.instance.instance);
  expect(webxdcStore.getState().minimized[0]?.suspended).toBe(true);
  expect(warn).not.toHaveBeenCalled();

  vi.mocked(webxdcReclaim).mockRejectedValueOnce({ code: "webxdc_busy" });
  await expect(reclaimYapp(runner.instance.instance)).resolves.toBeUndefined();
  expect(warn).toHaveBeenCalledWith(expect.stringContaining("reclaim failed"), "webxdc_busy");
  expect(webxdcStore.getState().minimized[0]?.suspended).toBeUndefined();

  webxdcStore.setState({ accountId, minimized: [suspended], runner: null });
  vi.mocked(webxdcReclaim).mockResolvedValueOnce({ storageError: true } as Awaited<ReturnType<typeof webxdcReclaim>>);
  await expect(reclaimYapp(runner.instance.instance)).resolves.toBeUndefined();
  expect(warn).toHaveBeenCalledWith(expect.stringContaining("could not save"));
  expect(webxdcStore.getState().minimized[0]?.suspended).toBe(true);
});

it("keeps a third mobile runner live when the LRU bubble cannot be reclaimed as idle", async () => {
  vi.stubGlobal("navigator", { userAgent: "Android" });
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const first = { ...runner, phase: "open" as const, instance: { ...runner.instance, instance: "1".repeat(32) } };
  const second = { ...direct, phase: "open" as const, instance: { ...direct.instance, instance: "2".repeat(32) } };
  const third = { ...direct, phase: "open" as const, instance: { ...direct.instance, instance: "3".repeat(32) } };
  webxdcStore.setState({ runner: first, minimized: [] });
  minimizeYapp();
  webxdcStore.setState({ runner: second });
  minimizeYapp();
  startWebxdcRunner(third);
  expect(webxdcStore.getState().minimized.find((item) => item.instance.instance === first.instance.instance)?.suspended)
    .toBe(true);

  vi.mocked(webxdcReclaim).mockRejectedValueOnce({ code: "webxdc_busy" });
  await reclaimYapp(first.instance.instance);
  const state = webxdcStore.getState();
  expect(warn).toHaveBeenCalled();
  expect(state.minimized.find((item) => item.instance.instance === first.instance.instance)?.suspended)
    .toBeUndefined();
  expect(liveYappSessions(state.runner, state.minimized)).toHaveLength(3);
});

it("keeps the one-view replacement policy on desktop", async () => {
  webxdcStore.setState({ runner: { ...runner, phase: "open" } });
  minimizeYapp();
  expect(webxdcStore.getState().runner).not.toBeNull();
  await start();
  expect(webxdcClose).toHaveBeenCalledOnce();
});
