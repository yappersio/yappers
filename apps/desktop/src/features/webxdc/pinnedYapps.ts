// The pinned Yapps strip's model (2026-11-29): which of a chat's pinned messages are Yapps, read
// from the shared pin register the pinned list already uses -- a Yapp instance is a message, so
// pinning its message pins the Yapp. Pure: the pinned page and the instances this device holds go
// in, the strip's entries come out (newest pin first, as the pinned list orders them).

import type { ConversationMessageSnapshot, DmAttachmentSnapshot } from "../../bridge/backend";
import type { ScopedMessage, ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import type { WebxdcChannelInstance, WebxdcInstance } from "../../bridge/webxdcBridge";

/** The most Yapps the strip shows; the pinned list has every pin. */
export const MAX_PINNED_YAPPS = 8;

export interface PinnedDmYapp {
  instance: WebxdcInstance;
  bundle: DmAttachmentSnapshot;
  outgoing: boolean;
}

export interface PinnedChannelYapp {
  instance: WebxdcChannelInstance;
  bundle: ScopedMessageAttachment;
  authorAccountId: string;
}

function isBundle(fileName: string): boolean {
  return fileName.toLowerCase().endsWith(".xdc");
}

/** A DM's pinned Yapps: pinned messages whose bundle is one of the conversation's instances. */
export function dmPinnedYapps(
  pinned: readonly ConversationMessageSnapshot[],
  instances: readonly WebxdcInstance[],
): PinnedDmYapp[] {
  const out: PinnedDmYapp[] = [];
  for (const message of pinned) {
    const instance = instances.find((candidate) => candidate.deliveryId === message.deliveryId);
    const bundle = instance === undefined
      ? undefined
      : message.attachments.find((file) => file.contentId === instance.bundleContentId);
    if (instance === undefined || bundle === undefined || instance.needsNewer) continue;
    out.push({ instance, bundle, outgoing: message.direction === "outgoing" });
    if (out.length === MAX_PINNED_YAPPS) break;
  }
  return out;
}

/** The pinned channel messages that may carry a Yapp: the ones whose instance is worth reading. */
export function channelBundleMessages(pinned: readonly ScopedMessage[]): ScopedMessage[] {
  return pinned.filter((message) =>
    message.content.kind === "available" && message.content.attachments.some((file) => isBundle(file.fileName)));
}

/** A channel's pinned Yapps, once their instances are read (`channelApps` by create operation). */
export function channelPinnedYapps(
  pinned: readonly ScopedMessage[],
  apps: ReadonlyMap<string, WebxdcChannelInstance | null>,
): PinnedChannelYapp[] {
  const out: PinnedChannelYapp[] = [];
  for (const message of channelBundleMessages(pinned)) {
    const instance = apps.get(message.createOperationId);
    if (instance === undefined || instance === null || instance.needsNewer || message.content.kind !== "available") continue;
    const bundle = message.content.attachments.find((file) => file.originOperationId === instance.bundleOriginId);
    if (bundle === undefined) continue;
    out.push({ instance, bundle, authorAccountId: message.authorAccountId });
    if (out.length === MAX_PINNED_YAPPS) break;
  }
  return out;
}
