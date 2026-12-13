// Mutation orchestration for the scoped Space shell (ADR 0055 plan slice
// S7b2b): create Space, create channel, edit/delete a channel message, and
// mark-as-read (a text send goes through `scopedSendQueue.ts`). Each function calls exactly one typed bridge command
// and then re-runs the matching already-tested store fetch/load so the
// store's own generation guard is the only thing that ever writes a
// message/channel/space list into the store -- these actions never write a
// synthetic row themselves (the frontend rule "Optimistic UI may express pending
// intent, never unproven durable outcome"; the brief's own "never render a
// sent message before the backend confirms it and the store refetches").
// An edit or a delete also reads again the rows around its message when the
// newest page does not hold them (audit FE-01): an older loaded page shows
// the new text or the tombstone as soon as the action completes.
// Callers track their own local pending/error UI state around the returned
// result; nothing here touches component state.

import {
  scopedCreateChannel,
  scopedCreateSpace,
  type ScopedChannelAccessChoice,
  type ScopedChannelType,
} from "../../bridge/scopedSpacesBridge";
import {
  scopedDeleteMessage,
  scopedEditMessage,
} from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import {
  loadScopedChannelMessages,
  markScopedChannelRead,
  revalidateScopedChannelMessage,
} from "./scopedChannelMessagesQuery";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export type ScopedActionResult = { ok: true } | { ok: false; errorCode: string };

/** `defaultChannelsErrorCode` is why the new Space lacks its first channels, else `null` (plan slice T15). */
export async function createScopedSpaceAction(
  store: ScopedSpaceQueryStore,
  name: string,
  joinPolicy: import("../../bridge/scopedJoinBridge").ScopedJoinPolicy,
): Promise<
  { ok: true; spaceId: string; defaultChannelsErrorCode: string | null } | { ok: false; errorCode: string }
> {
  try {
    const response = await scopedCreateSpace(name, joinPolicy);
    await fetchScopedSpaceList(store);
    uiSound("created");
    return {
      ok: true,
      spaceId: response.spaceId,
      defaultChannelsErrorCode: response.defaultChannelsErrorCode,
    };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * `access` is who may read and write the channel beside its creator (ADR 0055 plan slice S36c);
 * `icon` the library icon shown before its name, or `null` for none (test round 1, T19).
 */
export async function createScopedChannelAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  name: string,
  access: ScopedChannelAccessChoice,
  channelType: ScopedChannelType,
  icon: string | null,
): Promise<{ ok: true; channelId: string } | { ok: false; errorCode: string }> {
  try {
    const response = await scopedCreateChannel(spaceId, name, access, channelType, icon);
    await fetchScopedSpaceChannels(store, spaceId);
    uiSound("created");
    return { ok: true, channelId: response.channelId };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function editScopedMessageAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  createOperationId: string,
  text: string,
  references: readonly import("../../state/sendIntents").SpaceReference[] = [],
): Promise<ScopedActionResult> {
  try {
    await scopedEditMessage(spaceId, channelId, createOperationId, text, references);
    await refreshScopedMessage(store, spaceId, channelId, createOperationId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function deleteScopedMessageAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  createOperationId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedDeleteMessage(spaceId, channelId, createOperationId);
    await refreshScopedMessage(store, spaceId, channelId, createOperationId);
    uiSound("deleted");
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** The newest page, then the rows around one changed message when that page does not hold them. */
async function refreshScopedMessage(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  createOperationId: string,
): Promise<void> {
  await loadScopedChannelMessages(store, spaceId, channelId);
  await revalidateScopedChannelMessage(store, spaceId, channelId, { createOperationId });
}

/**
 * Marks a channel read against its newest loaded message, but only when
 * that message is not already the one last marked -- called from the
 * channel view whenever it is showing the latest page (brief: "Mark the
 * channel read up to the newest visible message when the view shows the
 * latest page"). Returns the operation id now considered marked, so the
 * caller can hold it (e.g. in a ref) and pass it back in as `lastMarked` on
 * the next call.
 */
export async function markScopedChannelReadIfNewest(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  newestOperationId: string | null,
  lastMarked: string | null,
): Promise<string | null> {
  if (newestOperationId === null || newestOperationId === lastMarked) {
    return lastMarked;
  }
  await markScopedChannelRead(store, spaceId, channelId, newestOperationId);
  return newestOperationId;
}
