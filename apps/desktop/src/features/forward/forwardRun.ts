// Runs one forward through the normal send paths, one chosen chat after another: text through
// the text send, files staged from this device's own copies into the target's tray and sent like
// picked files (encrypted afresh under the target's keys), a sticker stored once and sent as the
// forwarder's own sticker. Every send carries the forwarded label; the backend applies each
// target's rules as for any send (write access, attach rule, slow mode, AutoMod, chat lock). The
// source chat's lock ends the run: what was not handed to a send by then is not sent.

import { directStickerBytes, discardSpaceAttachmentSelection, sendDirectMessage, sendDirectSticker, type SpaceAttachmentSelection } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { stageForwardedAttachment, type FilesTarget } from "../../bridge/composerAttachmentsBridge";
import { discardDmAttachmentSelection, dmSendAttachments } from "../../bridge/dmAttachmentsBridge";
import { scopedSendAttachments } from "../../bridge/scopedAttachmentsBridge";
import { expressionsDelete, expressionsStoreSticker, scopedSendSticker, scopedStickerBytes } from "../../bridge/scopedExpressionsBridge";
import { scopedSendMessage } from "../../bridge/scopedMessagesBridge";
import { outgoingVideoPosters } from "../attachments/outgoingVideoPosters";
import { usePersonalStickers } from "../expressions/personalStickerStore";
import type { ForwardFile, ForwardOutcome, ForwardPayload, ForwardStickerSource, ForwardTarget } from "./forwardModel";

function filesTarget(target: ForwardTarget): FilesTarget {
  return target.kind === "dm"
    ? { kind: "dm", peerAccountId: target.peerAccountId }
    : { kind: "space", spaceId: target.spaceId, channelId: target.channelId };
}

function fileSource(file: ForwardFile) {
  return file.kind === "space"
    ? { kind: "spaceChannel" as const, spaceId: file.spaceId, channelId: file.channelId, createOperationId: file.createOperationId, originOperationId: file.originOperationId }
    : { kind: "directMessage" as const, peerAccountId: file.peerAccountId, deliveryId: file.deliveryId, contentId: file.contentId };
}

function stickerBytes(sticker: ForwardStickerSource): Promise<Uint8Array> {
  return sticker.kind === "space"
    ? scopedStickerBytes(sticker.spaceId, sticker.channelId, sticker.createOperationId)
    : directStickerBytes(sticker.peerAccountId, sticker.deliveryId);
}

async function discardSelection(target: ForwardTarget, selection: SpaceAttachmentSelection): Promise<void> {
  try {
    if (target.kind === "dm") await discardDmAttachmentSelection(target.peerAccountId, selection.selectionToken);
    else await discardSpaceAttachmentSelection(target.spaceId, target.channelId, selection.selectionToken);
  } catch {
    // The selection expires on its own; its staged copies go with it.
  }
}

/** Refuses to go on once the forward has ended. */
function assertGoing(going: () => boolean): void {
  if (!going()) throw { code: "chat_locked" };
}

async function forwardFiles(payload: ForwardPayload, target: ForwardTarget, going: () => boolean): Promise<void> {
  let selection: SpaceAttachmentSelection | null = null;
  try {
    for (const file of payload.files) {
      const base: { selectionToken: string; generation: number } | null = selection === null
        ? null : { selectionToken: selection.selectionToken, generation: selection.generation };
      selection = await stageForwardedAttachment(fileSource(file), filesTarget(target), base);
      assertGoing(going);
    }
    if (selection === null) return;
    const ref = { selectionToken: selection.selectionToken, generation: selection.generation };
    const caption = payload.text.trim().length === 0 ? null : payload.text;
    if (target.kind === "dm") {
      // A video's poster is drawn again from the staged copy, as for a picked file. The host takes
      // none with a forward into a Space or a group.
      const posters = await outgoingVideoPosters(
        { kind: "directMessage", peerAccountId: target.peerAccountId }, ref, selection.files, undefined, going);
      assertGoing(going);
      await dmSendAttachments(target.peerAccountId, caption, ref, null, true, posters);
    } else await scopedSendAttachments(target.spaceId, target.channelId, caption, ref, null, [], [], null, true);
  } catch (error) {
    if (selection !== null) await discardSelection(target, selection);
    throw error;
  }
}

async function forwardOne(payload: ForwardPayload, target: ForwardTarget, stickerId: string | null, going: () => boolean): Promise<void> {
  assertGoing(going);
  if (payload.sticker !== null && stickerId !== null) {
    const title = payload.sticker.title;
    if (target.kind === "dm") await sendDirectSticker(target.peerAccountId, stickerId, title, null, null, true);
    else await scopedSendSticker(target.spaceId, target.channelId, { kind: "personal", stickerId, title }, null, null, true);
    return;
  }
  if (payload.files.length > 0) {
    await forwardFiles(payload, target, going);
    return;
  }
  if (target.kind === "dm") await sendDirectMessage(target.peerAccountId, payload.text, null, null, true);
  else await scopedSendMessage(target.spaceId, target.channelId, payload.text, null, [], [], null, null, true);
}

/**
 * Forwards `payload` to every chat in `targets`, in order, and says how each went. A sticker is
 * stored once in this account's sticker store for the sends, and removed again afterwards only
 * when this forward wrote the file and the reader has not kept it among their own stickers: the
 * store is shared with received DM, pack and Space stickers, which must keep rendering. `going` is
 * asked before every send: once it says no, the chats not sent to yet fail as `chat_locked`.
 */
export async function runForward(
  payload: ForwardPayload,
  targets: readonly ForwardTarget[],
  going: () => boolean = () => true,
): Promise<ForwardOutcome[]> {
  let stickerId: string | null = null;
  let stickerCreated = false;
  if (payload.sticker !== null) {
    try {
      const stored = await expressionsStoreSticker(await stickerBytes(payload.sticker));
      stickerId = stored.stickerId;
      stickerCreated = stored.created;
    } catch (error) {
      const errorCode = commandErrorCode(error);
      return targets.map((target) => ({ target, ok: false as const, errorCode }));
    }
  }
  const outcomes: ForwardOutcome[] = [];
  for (const target of targets) {
    try {
      await forwardOne(payload, target, stickerId, going);
      outcomes.push({ target, ok: true });
    } catch (error) {
      outcomes.push({ target, ok: false, errorCode: commandErrorCode(error) });
    }
  }
  if (stickerId !== null && stickerCreated) {
    const kept = usePersonalStickers.getState().document.stickers.some((entry) => entry.id === stickerId);
    if (!kept) void expressionsDelete(stickerId).catch(() => undefined);
  }
  return outcomes;
}
