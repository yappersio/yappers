// The runner's host side as the pane drives it (note 33, S4): fetch the bundle like any chat file
// when this device does not hold it, open the native view over the pane's box, and close it on
// every exit the UI sees (the close button, the chat or app locking, Remove). The host itself
// closes it on an account swap, a wipe and quit.

import { commandErrorCode } from "../../bridge/commandErrors";
import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { scopedChannelMessagesAround } from "../../bridge/scopedMessagesBridge";
import {
  webxdcClose,
  webxdcOpen,
  webxdcReclaim,
  type WebxdcChannelInstance,
  type WebxdcRect,
  type WebxdcStatus,
} from "../../bridge/webxdcBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { attachmentMetadataSnapshot } from "../../shared/files/attachmentSafety";
import { dmTransferKey, dmTransfers, type DmTransfer } from "../messages/dmAttachmentStore";
import { cancelScopedAttachmentFetch, downloadScopedAttachment } from "../scopedSpaces/scopedAttachmentReceiveActions";
import { clearWebxdcRunner, unsuspendYapp, webxdcStore, type WebxdcRunner } from "./webxdcStore";

/** The view's box in whole CSS pixels, as the host's rect check wants it. */
export function viewRect(box: { left: number; top: number; width: number; height: number }): WebxdcRect | null {
  const rect = {
    x: Math.max(0, Math.round(box.left)),
    y: Math.max(0, Math.round(box.top)),
    width: Math.round(box.width),
    height: Math.round(box.height),
  };
  return rect.width >= 1 && rect.height >= 1 ? rect : null;
}

/** What fetches a Yapp's bundle: the instance, its chat and the bundle's file in the message. */
export type WebxdcBundleSource = Pick<WebxdcRunner, "instance" | "chat" | "bundle">;

export interface BundleProgress {
  waiting: boolean;
  fraction?: number;
}

type Report = (progress: BundleProgress | null) => void;

function checkAttempt(accountId: string, signal?: AbortSignal): void {
  if (signal?.aborted) throw { code: "attachment_fetch_cancelled" };
  if (webxdcStore.getState().accountId !== accountId) throw { code: "account_switching" };
}

/** Progress is advisory. The transfer itself decides success, even if no bytes were reported. */
function trackDownload(kind: "dm" | "space", id: string, report: Report) {
  let active = true;
  let waiting = false;
  let fraction: number | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const read = async () => {
    try {
      const rows = await attachmentDownloadProgress();
      if (!active) return;
      const row = rows.find((item) => item.kind === kind && item.id === id);
      if (row && row.totalBytes > 0) {
        fraction = Math.min(1, row.receivedBytes / row.totalBytes);
        report({ waiting: false, fraction });
      } else if (waiting) report({ waiting, fraction });
    } catch {
      // Keep the last progress while the native reporter is unavailable.
    }
    if (active) timer = setTimeout(read, waiting ? 1500 : 500);
  };
  report({ waiting });
  void read();
  return {
    waiting(received?: number, total?: number) {
      if (!active) return;
      waiting = true;
      if (received !== undefined && total) fraction = Math.max(fraction ?? 0, received / total);
      report({ waiting, fraction });
    },
    stop() {
      if (!active) return;
      active = false;
      clearTimeout(timer);
      report(null);
    },
  };
}

/** A second card may have already started this exact DM transfer. Join its result. */
function existingDmTransfer(key: string, signal?: AbortSignal): Promise<DmTransfer | undefined> {
  return new Promise((resolve) => {
    const check = () => {
      const transfer = dmTransfers.store.getState().transfers.get(key);
      if (!signal?.aborted && transfer?.kind === "downloading") return;
      unsubscribe();
      signal?.removeEventListener("abort", check);
      resolve(transfer);
    };
    const unsubscribe = dmTransfers.store.subscribe(check);
    signal?.addEventListener("abort", check);
    check();
  });
}

/** The backend owns holder discovery and retry. Read only this file's message, even off screen. */
async function waitForBundle(
  accountId: string,
  source: WebxdcChannelInstance,
  signal: AbortSignal,
  progress: ReturnType<typeof trackDownload>,
): Promise<void> {
  const { roomId, channelId, operationId, bundleOriginId } = source;
  progress.waiting();
  for (;;) {
    checkAttempt(accountId, signal);
    await new Promise<void>((resolve) => {
      const wake = () => {
        clearTimeout(timer);
        signal.removeEventListener("abort", wake);
        resolve();
      };
      const timer = setTimeout(wake, 2000);
      signal.addEventListener("abort", wake);
    });
    checkAttempt(accountId, signal);
    const page = await scopedChannelMessagesAround(roomId, channelId, operationId, 1);
    checkAttempt(accountId, signal);
    if (page.locked) throw { code: "chat_locked" };
    const message = page.messages.find((row) => row.createOperationId === operationId);
    const file = message?.content.kind === "available"
      ? message.content.attachments.find((item) => item.originOperationId === bundleOriginId)
      : undefined;
    if (file?.state === "available") return;
    if (file?.state !== "waiting") throw { code: "webxdc_bundle_missing" };
    if (!file.wait?.retrying) progress.waiting(file.wait?.receivedBytes, file.ciphertextBytes);
  }
}

/** Open follows a queued transfer until completion or cancellation. Save has no waiting pane. */
export async function ensureWebxdcBundle(
  { instance, chat, bundle }: WebxdcBundleSource,
  attempt?: { signal: AbortSignal; report: Report },
): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) throw { code: "account_switching" };
  const signal = attempt?.signal;
  checkAttempt(accountId, signal);
  const metadata = attachmentMetadataSnapshot(bundle);
  const dm = chat.kind === "dm" && "deliveryId" in instance ? {
    accountId, peerAccountId: chat.peerAccountId, deliveryId: instance.deliveryId, contentId: instance.bundleContentId,
  } : null;
  const space = chat.kind !== "dm" && "operationId" in instance ? instance : null;
  if (!dm && !space) throw { code: "webxdc_instance_missing" };
  const id = "deliveryId" in instance ? instance.bundleContentId : instance.bundleOriginId;
  const progress = attempt && trackDownload(dm ? "dm" : "space", id, attempt.report);
  const cancel = () => {
    progress?.stop();
    if (webxdcStore.getState().accountId !== accountId) return;
    if (dm) void dmTransfers.cancel(dm, metadata);
    if (space) void cancelScopedAttachmentFetch(space.roomId, space.channelId, space.bundleOriginId);
  };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    if (space) {
      const result = await downloadScopedAttachment(
        space.roomId, space.channelId, space.operationId, space.bundleOriginId, "manual", metadata,
      );
      if (!result.ok) throw { code: result.errorCode };
      if (result.waiting) {
        if (!signal || !progress) throw { code: "webxdc_bundle_missing" };
        await waitForBundle(accountId, space, signal, progress);
      }
    } else if (dm) {
      const result = await dmTransfers.download(dm, "manual", metadata);
      const settled = result.kind === "running"
        ? await existingDmTransfer(dmTransferKey(dm, "manual", metadata), signal)
        : result;
      if (settled?.kind === "failed") throw { code: settled.code };
      if (settled?.kind !== "done" && settled?.kind !== "available") throw { code: "attachment_fetch_cancelled" };
    }
    checkAttempt(accountId, signal);
  } finally {
    signal?.removeEventListener("abort", cancel);
    progress?.stop();
  }
}

const pendingCloses = new Map<string, Promise<void>>();

function trackClose(instance: string, operation: () => Promise<void>): Promise<void> {
  const existing = pendingCloses.get(instance);
  if (existing !== undefined) return existing;
  const promise = operation().finally(() => {
    if (pendingCloses.get(instance) === promise) pendingCloses.delete(instance);
  });
  pendingCloses.set(instance, promise);
  // Pane cleanup and open waiters observe rejections themselves; never leave one unhandled.
  promise.catch(() => undefined);
  return promise;
}

/** Await every in-flight close/reclaim, rechecking account and cancellation afterwards. */
async function waitForPendingCloses(accountId: string, signal: AbortSignal): Promise<void> {
  for (;;) {
    checkAttempt(accountId, signal);
    const pending = [...pendingCloses.values()];
    if (pending.length === 0) return;
    let stop: (() => void) | undefined;
    const aborted = new Promise<void>((resolve) => {
      if (signal.aborted) {
        resolve();
        return;
      }
      stop = () => resolve();
      signal.addEventListener("abort", stop, { once: true });
    });
    await Promise.race([Promise.all(pending.map((item) => item.catch(() => undefined))), aborted]);
    if (stop !== undefined) signal.removeEventListener("abort", stop);
    checkAttempt(accountId, signal);
  }
}

/** Retry also rechecks local availability through the file fetcher's preflight. */
export async function openRunner(
  runner: WebxdcRunner, rect: WebxdcRect, signal: AbortSignal, report: Report,
): Promise<WebxdcStatus> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) throw { code: "account_switching" };
  // A pane immediately replaced or unmounted must not begin a native transfer.
  await Promise.resolve();
  checkAttempt(accountId, signal);
  const fetchFirst = runner.bundle.state !== "available" || runner.attempt > 0;
  if (fetchFirst) await ensureWebxdcBundle(runner, { signal, report });
  checkAttempt(accountId, signal);
  if (!isMobileRuntime()) await webxdcClose();
  else await waitForPendingCloses(accountId, signal);
  const open = () => {
    checkAttempt(accountId, signal);
    return webxdcOpen(runner.instance.instance, rect, runner.selfName, runner.instance.bundleHash, runner.senderName);
  };
  try {
    return await open();
  } catch (error) {
    if (fetchFirst || commandErrorCode(error) !== "webxdc_bundle_missing") throw error;
    checkAttempt(accountId, signal);
    await ensureWebxdcBundle(runner, { signal, report });
    return open();
  }
}

/** Close the native view and the pane. A host that already closed it answers the same. */
export async function closeWebxdcRunner(): Promise<void> {
  const instance = webxdcStore.getState().runner?.instance.instance;
  if (!instance) return;
  clearWebxdcRunner();
  await trackClose(instance, async () => {
    try {
      await webxdcClose(instance);
    } catch {
      // Nothing was open on the host side; the pane is gone either way.
    }
  });
}

/**
 * Close the view only while it still shows `instance`: a pane that went away late must never take
 * down the app that replaced it.
 */
export function closeIfShowing(instance: string): Promise<void> {
  return trackClose(instance, async () => {
    try {
      await webxdcClose(instance);
    } catch {
      // Nothing is open on the host side.
    }
  });
}

/**
 * Reclaim a suspended runner: hand its queued edits to the host, save and close it. A failure
 * keeps the native view and restores the live bubble so nothing accepted is discarded.
 */
export function reclaimYapp(instance: string): Promise<void> {
  return trackClose(instance, async () => {
    let status: WebxdcStatus;
    try {
      status = await webxdcReclaim(instance);
    } catch (error) {
      unsuspendYapp(instance);
      throw error;
    }
    // The native view is closed now; keep the bubble suspended (reopening starts fresh) and
    // surface the storage refusal rather than pretending the reclaim succeeded.
    if (status.storageError) throw { code: "webxdc_storage_unavailable" };
  });
}
