// Reactions and pins on Space channel messages (ADR 0055 plan slice S42d).
//
// A reaction toggle is shown at once: the chip bar expresses the pending
// intent by patching the cached message's chips (`toggleScopedReaction`),
// then the backend is asked, and the channel's newest page is refetched, so
// the store's own load replaces the patch with what the backend holds. A
// refusal rolls the patch back with the inverse toggle (idempotent, so a
// refetch that landed meanwhile is never undone twice) and returns the
// error for the caller's toast. Pins change nothing before the backend
// confirms them: pin and unpin refetch the page (each message's pinned
// flag) and the channel list (its pinned count). A message older than the
// newest page has the rows around it read again too (audit FE-01).

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedPinMessage, scopedSetReaction, scopedUnpinMessage } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import { loadScopedChannelMessages, revalidateScopedChannelMessage } from "./scopedChannelMessagesQuery";
import { toggleScopedReaction } from "./scopedReactionModel";
import { announceThreadReaction } from "./threads/threadReactionPatches";
import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Rewrites one cached message of a channel's page list; nothing when it is not cached. */
function patchCachedMessage(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  messageId: string,
  patch: (message: ScopedMessage) => ScopedMessage,
): void {
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const entry = store.getState().entries[key];
  if (entry?.kind !== "messages") return;
  const index = entry.messages.findIndex((message) => message.messageId === messageId);
  if (index < 0) return;
  const messages = entry.messages.map((message, at) => (at === index ? patch(message) : message));
  store.getState().replace(key, { ...entry, messages });
}

/**
 * Adds (`present`) or withdraws the reader's reaction with `emoji`: shown at
 * once, rolled back on refusal.
 */
export async function setScopedReactionAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  messageId: string,
  emoji: string,
  present: boolean,
): Promise<ScopedActionResult> {
  const toggle = (on: boolean) => {
    patchCachedMessage(store, spaceId, channelId, messageId, (message) => ({
      ...message,
      reactions: toggleScopedReaction(message.reactions, emoji, on),
    }));
    // An open thread panel reads its own messages: it shows the toggle at once too.
    announceThreadReaction({ spaceId, channelId, messageId, emoji, present: on });
  };
  toggle(present);
  try {
    await scopedSetReaction(spaceId, channelId, messageId, emoji, present);
  } catch (error) {
    toggle(!present);
    return { ok: false, errorCode: commandErrorCode(error) };
  }
  uiSound(present ? "reactionAdd" : "reactionRemove");
  await loadScopedChannelMessages(store, spaceId, channelId);
  await revalidateScopedChannelMessage(store, spaceId, channelId, { messageId });
  return { ok: true };
}

/** Pins (`pinned`) or unpins a message, then refetches the page and the channel list. */
export async function setScopedPinAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  messageId: string,
  pinned: boolean,
): Promise<ScopedActionResult> {
  try {
    if (pinned) await scopedPinMessage(spaceId, channelId, messageId);
    else await scopedUnpinMessage(spaceId, channelId, messageId);
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
  await Promise.all([
    loadScopedChannelMessages(store, spaceId, channelId).then(() =>
      revalidateScopedChannelMessage(store, spaceId, channelId, { messageId }),
    ),
    fetchScopedSpaceChannels(store, spaceId),
  ]);
  return { ok: true };
}
