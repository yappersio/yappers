// The runner's host side as the pane drives it (note 33, S4): fetch the bundle like any DM file
// when this device does not hold it, open the native view over the pane's box, and close it on
// every exit the UI sees (the close button, the chat or app locking, Remove). The host itself
// closes it on an account swap, a wipe and quit.

import { commandErrorCode } from "../../bridge/commandErrors";
import { webxdcClose, webxdcOpen, webxdcPlatformStatus, type WebxdcRect, type WebxdcStatus } from "../../bridge/webxdcBridge";
import { attachmentMetadataSnapshot } from "../../shared/files/attachmentSafety";
import { dmTransfers } from "../messages/dmAttachmentStore";
import { downloadScopedAttachment } from "../scopedSpaces/scopedAttachmentReceiveActions";
import { clearWebxdcRunner, webxdcStore, type WebxdcRunner } from "./webxdcStore";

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

/** Make sure the bundle is on this device; throws the download's code when it is not. */
export async function ensureWebxdcBundle(runner: WebxdcBundleSource): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) throw { code: "account_switching" };
  if (runner.chat.kind !== "dm" || !("deliveryId" in runner.instance)) {
    // A channel's bundle is its message's file, fetched as any Space file (S5); an app room's is the
    // file its pin names (S6), checked against the pin's hash by the host before it runs.
    if (runner.chat.kind === "dm" || !("operationId" in runner.instance)) throw { code: "webxdc_instance_missing" };
    const fetched = await downloadScopedAttachment(
      runner.chat.roomId,
      runner.chat.channelId,
      runner.instance.operationId,
      runner.instance.bundleOriginId,
      "manual",
      runner.bundle,
    );
    if (!fetched.ok) throw { code: fetched.errorCode };
    if (fetched.waiting) throw { code: "webxdc_bundle_missing" };
    return;
  }
  if (runner.chat.kind !== "dm") throw { code: "webxdc_instance_missing" };
  const outcome = await dmTransfers.download(
    {
      accountId,
      peerAccountId: runner.chat.peerAccountId,
      deliveryId: runner.instance.deliveryId,
      contentId: runner.instance.bundleContentId,
    },
    "manual",
    attachmentMetadataSnapshot(runner.bundle),
  );
  if (outcome.kind === "failed") throw { code: outcome.code };
}

/**
 * Open `runner`'s instance over `rect`. A bundle that is not here yet is fetched first, and once
 * more if the host still reports it missing (another device's copy finished in between).
 */
export async function openRunner(runner: WebxdcRunner, rect: WebxdcRect): Promise<WebxdcStatus> {
  if (runner.bundle.state !== "available") await ensureWebxdcBundle(runner);
  // One app per window: whatever ran before (the app this one replaces) closes first.
  await webxdcClose();
  try {
    return await webxdcOpen(runner.instance.instance, rect, runner.selfName, runner.instance.bundleHash, runner.senderName);
  } catch (error) {
    if (commandErrorCode(error) !== "webxdc_bundle_missing") throw error;
    await ensureWebxdcBundle(runner);
    return webxdcOpen(runner.instance.instance, rect, runner.selfName, runner.instance.bundleHash, runner.senderName);
  }
}

/** Close the native view and the pane. A host that already closed it answers the same. */
export async function closeWebxdcRunner(): Promise<void> {
  if (webxdcStore.getState().runner === null) return;
  clearWebxdcRunner();
  try {
    await webxdcClose();
  } catch {
    // Nothing was open on the host side; the pane is gone either way.
  }
}

/**
 * Close the view only while it still shows `instance`: a pane that went away late must never take
 * down the app that replaced it.
 */
export async function closeIfShowing(instance: string): Promise<void> {
  try {
    if ((await webxdcPlatformStatus()).instance === instance) await webxdcClose();
  } catch {
    // Nothing is open on the host side.
  }
}
