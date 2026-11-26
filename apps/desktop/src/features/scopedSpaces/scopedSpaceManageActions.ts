// Mutation orchestration for renaming and deleting a Space and for editing and
// deleting a channel, and for setting a channel's slow mode (test round 1, T29a
// and T29b). Like the rest of this feature's actions, each calls exactly one
// bridge command and then re-runs the cached fetch its change moves, so nothing
// here writes a row by hand and the backend's own invalidation refetches the
// same entries again. The slow-mode setter is the thin exception: it only calls
// the bridge and lets the channel's own invalidation refetch the list.
//
// A deletion whose target is already gone (`scoped_not_found`: another device
// of the account, or the owner, got there first) is the outcome the caller
// asked for, so it answers `ok` after refreshing what it now knows.
//
// A deletion ends the call this device holds in what it deletes first (a Space
// or a channel; `callImpact.ts`): the call stands in a room that is going, and
// a call that will not end stops the deletion (`CALL_NOT_ENDED`).

import { scopedSetSlowMode } from "../../bridge/scopedModerationBridge";
import {
  scopedDeleteChannel,
  scopedDeleteSpace,
  scopedRenameSpace,
  scopedSetChannelChat,
  scopedUpdateChannel,
  type ScopedChannelUpdate,
} from "../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";
import { CALL_NOT_ENDED, endChannelCall, endSpaceCall } from "../calls/callImpact";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import {
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedVoiceParticipantsKey,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The error code a deletion treats as done: its target was deleted already. */
const ALREADY_DELETED = "scoped_not_found";

export async function renameScopedSpaceAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  name: string,
): Promise<ScopedActionResult> {
  try {
    await scopedRenameSpace(spaceId, name);
    await fetchScopedSpaceList(store);
    uiSound("successToast");
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * Deletes the Space for everyone. The list refresh then leaves the owner's own
 * copy out, and the Spaces route takes the reader off it
 * (`scopedSpaceDeparture.ts`).
 */
export async function deleteScopedSpaceAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  endCall: (spaceId: string) => Promise<boolean> = endSpaceCall,
): Promise<ScopedActionResult> {
  if (!(await endCall(spaceId))) return { ok: false, errorCode: CALL_NOT_ENDED };
  try {
    await scopedDeleteSpace(spaceId);
  } catch (error) {
    const errorCode = commandErrorCode(error);
    if (errorCode !== ALREADY_DELETED) return { ok: false, errorCode };
  }
  await fetchScopedSpaceList(store);
  uiSound("deleted");
  return { ok: true };
}

export async function updateScopedChannelAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  update: ScopedChannelUpdate,
): Promise<ScopedActionResult> {
  try {
    await scopedUpdateChannel(spaceId, channelId, update);
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** #214: sets or clears a voice or app channel's own chat, then reads the channel list again. */
export async function setScopedChannelChatAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  chat: string | null,
): Promise<ScopedActionResult> {
  try {
    await scopedSetChannelChat(spaceId, channelId, chat);
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Sets a channel's slow mode; a thin bridge call so the Create channel flow can retry it. */
export async function setScopedSlowModeAction(
  spaceId: string,
  channelId: string,
  seconds: number,
): Promise<ScopedActionResult> {
  try {
    await scopedSetSlowMode(spaceId, channelId, seconds);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * Deletes the channel for everyone, then drops what this device cached of it
 * (its message page, its access list and its call's participants), so nothing
 * of a deleted channel lingers or counts against the store's bound.
 */
export async function deleteScopedChannelAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  endCall: (spaceId: string, channelId: string) => Promise<boolean> = endChannelCall,
): Promise<ScopedActionResult> {
  if (!(await endCall(spaceId, channelId))) return { ok: false, errorCode: CALL_NOT_ENDED };
  try {
    await scopedDeleteChannel(spaceId, channelId);
  } catch (error) {
    const errorCode = commandErrorCode(error);
    if (errorCode !== ALREADY_DELETED) return { ok: false, errorCode };
  }
  await fetchScopedSpaceChannels(store, spaceId);
  store.getState().remove(scopedChannelMessagesKey(spaceId, channelId));
  store.getState().remove(scopedChannelAccessKey(spaceId, channelId));
  store.getState().remove(scopedVoiceParticipantsKey(spaceId, channelId));
  uiSound("deleted");
  return { ok: true };
}
