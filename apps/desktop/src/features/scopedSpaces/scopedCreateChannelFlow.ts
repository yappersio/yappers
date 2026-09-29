// The Create channel form's steps (test round 1, plan slice F), pure apart
// from the two actions they call: the type (text or voice), the name, the
// category and the private switch. The channel is made first. A category
// other than none is a move after it, so a failure there is reported while
// the channel, which exists by then, still opens; another press of the form's
// button repeats only the move.

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedCategorySummary, ScopedChannelType } from "../../bridge/scopedSpacesBridge";
import type { MessageCatalog } from "../../i18n/types";

import { moveScopedChannelAction } from "./scopedCategoryActions";
import { scopedChannelAccessChoice, scopedGranteeKey } from "./scopedChannelAccessModel";
import { scopedChannelMoveToCategoryNeighbors } from "./scopedChannelOrder";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** A channel name is at most this many UTF-8 bytes on the wire (`ROOM_CHANNEL_NAME_BYTES`). */
export const CHANNEL_NAME_MAX_BYTES = 100;

/** The name field's error line, else `null`: a channel needs a name, and one that fits the wire. */
export function channelNameError(name: string, messages: MessageCatalog): string | null {
  const trimmed = name.trim();
  if (trimmed.length === 0) return messages.scopedSpaces.channelNameRequired;
  if (new TextEncoder().encode(trimmed).length > CHANNEL_NAME_MAX_BYTES) {
    return messages.createForms.nameTooLong;
  }
  return null;
}

/**
 * `categoryId` while the Space still lists that category, else `null`: a
 * category archived since it was chosen is none.
 */
export function listedCategoryId(
  categories: readonly ScopedCategorySummary[],
  categoryId: string | null,
): string | null {
  return categories.some((category) => category.categoryId === categoryId) ? categoryId : null;
}

/** What the create-channel form holds while it is open. */
export interface CreateChannelState {
  name: string;
  channelType: ScopedChannelType;
  /** The category the channel goes into, or `null` for none. */
  categoryId: string | null;
  isPrivate: boolean;
  /** The members and roles a private channel adds beside its creator. */
  chosen: readonly ScopedChannelGrantee[];
  nameError: string | null;
  /** The channel, once it exists. */
  createdChannelId: string | null;
}

export const CREATE_CHANNEL_START: CreateChannelState = {
  name: "",
  channelType: "text",
  categoryId: null,
  isPrivate: false,
  chosen: [],
  nameError: null,
  createdChannelId: null,
};

export type CreateChannelAction =
  | { kind: "open" }
  | { kind: "name"; value: string }
  | { kind: "nameError"; message: string }
  | { kind: "type"; value: ScopedChannelType }
  | { kind: "category"; value: string | null }
  | { kind: "private"; value: boolean }
  | { kind: "grantee"; grantee: ScopedChannelGrantee; checked: boolean }
  | { kind: "created"; channelId: string };

/**
 * The form's steps (pure): each opening starts empty; typing clears the
 * field's error; once the channel exists only the category can still change,
 * for its move is what is owed; turning the switch off forgets who was
 * picked, for an open channel names nobody.
 */
export function createChannelReducer(
  state: CreateChannelState,
  action: CreateChannelAction,
): CreateChannelState {
  switch (action.kind) {
    case "open":
      return CREATE_CHANNEL_START;
    case "nameError":
      return { ...state, nameError: action.message };
    case "category":
      return { ...state, categoryId: action.value };
    case "created":
      return { ...state, createdChannelId: action.channelId, nameError: null };
    default:
      break;
  }
  // The rest is locked once the channel exists.
  if (state.createdChannelId !== null) return state;
  switch (action.kind) {
    case "name":
      return { ...state, name: action.value, nameError: null };
    case "type":
      return { ...state, channelType: action.value };
    case "private":
      return { ...state, isPrivate: action.value, chosen: action.value ? state.chosen : [] };
    case "grantee": {
      const key = scopedGranteeKey(action.grantee);
      const without = state.chosen.filter((candidate) => scopedGranteeKey(candidate) !== key);
      return { ...state, chosen: action.checked ? [...without, action.grantee] : without };
    }
  }
}

/** What one press of the form's button came to. */
export type CreateChannelAttempt =
  /** The name cannot be sent: the name field's own line. */
  | { kind: "nameError"; message: string }
  /** No channel was made: the dialog's feedback line. */
  | { kind: "failed"; message: string }
  /** The channel exists; a failed category move carries the words for the feedback line. */
  | { kind: "created"; channelId: string; categoryError: string | null };

/** The ids of `categoryId`'s channels, in the order the cached channel list shows them. */
function categoryChannelIds(spaceId: string, categoryId: string): string[] {
  const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
  if (entry?.kind !== "channels") return [];
  return entry.channels
    .filter((channel) => channel.categoryId === categoryId)
    .map((channel) => channel.channelId);
}

/**
 * Makes the channel when it does not exist yet, then moves it to the end of
 * the chosen category, when one is chosen.
 */
export async function attemptCreateChannel(
  state: CreateChannelState,
  spaceId: string,
  messages: MessageCatalog,
): Promise<CreateChannelAttempt> {
  const text = messages.scopedSpaces;
  let channelId = state.createdChannelId;
  if (channelId === null) {
    const nameError = channelNameError(state.name, messages);
    if (nameError !== null) return { kind: "nameError", message: nameError };
    const made = await createScopedChannelAction(
      scopedSpaceQueryStore,
      spaceId,
      state.name.trim(),
      scopedChannelAccessChoice(state.isPrivate, state.chosen),
      state.channelType,
    );
    if (!made.ok) return { kind: "failed", message: text.errorMessage(made.errorCode) };
    channelId = made.channelId;
  }
  if (state.categoryId === null) return { kind: "created", channelId, categoryError: null };
  const moved = await moveScopedChannelAction(
    scopedSpaceQueryStore,
    spaceId,
    channelId,
    state.categoryId,
    scopedChannelMoveToCategoryNeighbors(categoryChannelIds(spaceId, state.categoryId), channelId),
  );
  return {
    kind: "created",
    channelId,
    categoryError: moved.ok
      ? null
      : messages.createForms.categorySaveFailed(text.errorMessage(moved.errorCode)),
  };
}
