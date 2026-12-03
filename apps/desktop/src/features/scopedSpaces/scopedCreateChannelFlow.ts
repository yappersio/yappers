// The Create channel form's steps (test round 1, plan slice F), pure apart
// from the actions they call: the kind (text, voice or announcement), the
// name, the icon, and the optional topic, slow mode, category and private
// switch. The channel is made first. Its topic and slow mode are saved after
// it, then a category other than none is a move, so a failure there is
// reported while the channel, which exists by then, still opens; another press
// of the form's button repeats only the steps still owed.

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelAccessChoice,
  ScopedChannelType,
} from "../../bridge/scopedSpacesBridge";
import type { MessageCatalog } from "../../i18n/types";

import { moveAndSyncScopedChannelAction, moveScopedChannelAction } from "./scopedCategoryActions";
import { scopedChannelAccessChoice, scopedGranteeKey } from "./scopedChannelAccessModel";
import { channelTopicError, normalizeChannelTopic } from "./scopedChannelEditModel";
import { scopedChannelMoveToCategoryNeighbors } from "./scopedChannelOrder";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { setScopedSlowModeAction, updateScopedChannelAction } from "./scopedSpaceManageActions";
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

/**
 * What the form makes, in the order it offers it: a text channel, a voice channel, an
 * announcement channel -- a text channel everyone reads and only chosen roles and members write in
 * -- or an app room (webxdc S6), a channel that runs one mini app for everyone in it. The backend
 * knows an announcement channel as a text channel with an announcement access choice. A forum
 * (threads) is a channel whose top level is the list of its posts.
 */
export const SCOPED_CHANNEL_KINDS = ["text", "voice", "announcement", "app", "forum"] as const;

export type ScopedChannelKind = (typeof SCOPED_CHANNEL_KINDS)[number];

/** What the create-channel form holds while it is open. */
export interface CreateChannelState {
  name: string;
  channelKind: ScopedChannelKind;
  /** The icon shown before the channel's name (a library id), or `null` for the default glyph. */
  icon: string | null;
  /** The topic the channel header shows, before `normalizeChannelTopic`. */
  topic: string;
  /** The slow-mode interval in seconds; 0 is off. */
  slowModeSeconds: number;
  /** The category the channel goes into, or `null` for none. */
  categoryId: string | null;
  isPrivate: boolean;
  /** The members and roles a private channel adds beside its creator, or an announcement channel lets write. */
  chosen: readonly ScopedChannelGrantee[];
  nameError: string | null;
  topicError: string | null;
  /** The channel, once it exists. */
  createdChannelId: string | null;
}

export const CREATE_CHANNEL_START: CreateChannelState = {
  name: "",
  channelKind: "text",
  icon: null,
  topic: "",
  slowModeSeconds: 0,
  categoryId: null,
  isPrivate: false,
  chosen: [],
  nameError: null,
  topicError: null,
  createdChannelId: null,
};

export type CreateChannelAction =
  /** Each opening starts empty, in `categoryId` when the form was opened from a category's "+". */
  | { kind: "open"; categoryId?: string | null }
  | { kind: "name"; value: string }
  | { kind: "nameError"; message: string }
  | { kind: "topic"; value: string }
  | { kind: "topicError"; message: string }
  | { kind: "slowMode"; value: number }
  | { kind: "type"; value: ScopedChannelKind }
  | { kind: "icon"; value: string | null }
  | { kind: "category"; value: string | null }
  | { kind: "private"; value: boolean }
  | { kind: "grantee"; grantee: ScopedChannelGrantee; checked: boolean }
  | { kind: "created"; channelId: string };

/**
 * The form's steps (pure): each opening starts empty; typing clears the
 * field's error; once the channel exists only the category can still change,
 * for its move is what is owed; turning the switch off forgets who was
 * picked, for an open channel names nobody. Who may write an announcement
 * channel is not who reads and writes a private one, so choosing the
 * announcement kind, or leaving it, starts the picked list over, and an
 * announcement channel is never private.
 */
export function createChannelReducer(
  state: CreateChannelState,
  action: CreateChannelAction,
): CreateChannelState {
  switch (action.kind) {
    case "open":
      return { ...CREATE_CHANNEL_START, categoryId: action.categoryId ?? null };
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
    case "topic":
      return { ...state, topic: action.value, topicError: null };
    case "topicError":
      return { ...state, topicError: action.message };
    case "slowMode":
      return { ...state, slowModeSeconds: action.value };
    case "type":
      if (action.value === state.channelKind) return state;
      return action.value === "announcement" || state.channelKind === "announcement"
        ? { ...state, channelKind: action.value, isPrivate: false, chosen: [] }
        : { ...state, channelKind: action.value };
    case "icon":
      return { ...state, icon: action.value };
    case "private":
      if (state.channelKind === "announcement") return state;
      return { ...state, isPrivate: action.value, chosen: action.value ? state.chosen : [] };
    case "grantee": {
      const key = scopedGranteeKey(action.grantee);
      const without = state.chosen.filter((candidate) => scopedGranteeKey(candidate) !== key);
      return { ...state, chosen: action.checked ? [...without, action.grantee] : without };
    }
  }
}

/** The backend's channel type for a kind: a voice channel is voice, an app room an app room. */
export function scopedChannelTypeOf(kind: ScopedChannelKind): ScopedChannelType {
  return kind === "voice" ? "voice" : kind === "app" ? "app" : kind === "forum" ? "forum" : "text";
}

/** Who reads and writes the channel the form makes beside its creator (ADR 0055 plan slice S36c). */
export function createChannelAccess(state: CreateChannelState): ScopedChannelAccessChoice {
  return state.channelKind === "announcement"
    ? { kind: "announcement", writers: state.chosen }
    : scopedChannelAccessChoice(state.isPrivate, state.chosen);
}

/** What one press of the form's button came to. */
export type CreateChannelAttempt =
  /** The name cannot be sent: the name field's own line. */
  | { kind: "nameError"; message: string }
  /** The topic cannot be sent: the topic field's own line. */
  | { kind: "topicError"; message: string }
  /** No channel was made: the dialog's feedback line. */
  | { kind: "failed"; message: string }
  /** The channel exists; a failed topic, slow mode or category move carries the words for the feedback line. */
  | {
      kind: "created";
      channelId: string;
      /** The topic or the slow mode could not be saved; the channel exists. */
      settingsError?: string;
      categoryError: string | null;
      /** The channel was moved into its category but did not take the category's permissions, though they were asked for. */
      unsynced: boolean;
      /** An app room's Yapp could not be set; the room exists, empty. */
      appErrorCode?: string | null;
    };

/** The ids of `categoryId`'s channels, in the order the cached channel list shows them. */
function categoryChannelIds(spaceId: string, categoryId: string): string[] {
  const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
  if (entry?.kind !== "channels") return [];
  return entry.channels
    .filter((channel) => channel.categoryId === categoryId)
    .map((channel) => channel.channelId);
}

/** The optional-setting steps already saved in this dialog visit, so a retry sends only what is owed. */
export interface CreateChannelProgress {
  topic: boolean;
  slowMode: boolean;
  /** An app room's Yapp was set in this dialog visit. */
  app: boolean;
}

/**
 * Saves the optional settings the form carries, in the order it offers them:
 * the topic when one was typed (normalized as the wire takes it), then the
 * slow mode when one was chosen. The words for the settings that failed,
 * joined by a space, else `null`. A step `progress` already records as saved is
 * never sent again; otherwise a retry would re-send a value that already
 * landed.
 */
async function saveChannelSettings(
  state: CreateChannelState,
  spaceId: string,
  channelId: string,
  messages: MessageCatalog,
  progress: CreateChannelProgress | undefined,
): Promise<string | null> {
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const failures: string[] = [];
  const topic = normalizeChannelTopic(state.topic);
  if (progress?.topic !== true) {
    if (topic.length === 0) {
      if (progress) progress.topic = true;
    } else {
      const updated = await updateScopedChannelAction(scopedSpaceQueryStore, spaceId, channelId, { topic });
      if (updated.ok) { if (progress) progress.topic = true; }
      else failures.push(form.topicSaveFailed(text.errorMessage(updated.errorCode)));
    }
  }
  if (progress?.slowMode !== true) {
    if (state.slowModeSeconds <= 0) {
      if (progress) progress.slowMode = true;
    } else {
      const paced = await setScopedSlowModeAction(spaceId, channelId, state.slowModeSeconds);
      if (paced.ok) { if (progress) progress.slowMode = true; }
      else failures.push(form.slowModeSaveFailed(text.errorMessage(paced.errorCode)));
    }
  }
  return failures.length === 0 ? null : failures.join(" ");
}

/**
 * Makes the channel when it does not exist yet, then saves its topic and slow
 * mode, then moves it to the end of the chosen category, when one is chosen.
 * A creator who manages roles (`syncWithCategory`) has the channel follow that
 * category at once, so a channel made in a category starts synced with it
 * (0.0.1 test #39), moved and synced in one batch so it never exists in the
 * category without its rules.
 */
export async function attemptCreateChannel(
  state: CreateChannelState,
  spaceId: string,
  messages: MessageCatalog,
  syncWithCategory: boolean,
  progress?: CreateChannelProgress,
): Promise<CreateChannelAttempt> {
  const text = messages.scopedSpaces;
  let channelId = state.createdChannelId;
  if (channelId === null) {
    const nameError = channelNameError(state.name, messages);
    if (nameError !== null) return { kind: "nameError", message: nameError };
    const topicError = channelTopicError(state.topic, messages);
    if (topicError !== null) return { kind: "topicError", message: topicError };
    const made = await createScopedChannelAction(
      scopedSpaceQueryStore,
      spaceId,
      state.name.trim(),
      createChannelAccess(state),
      scopedChannelTypeOf(state.channelKind),
      state.icon,
    );
    if (!made.ok) return { kind: "failed", message: text.errorMessage(made.errorCode) };
    channelId = made.channelId;
  }
  const settingsError = await saveChannelSettings(state, spaceId, channelId, messages, progress);
  const settings = settingsError === null ? {} : { settingsError };
  if (state.categoryId === null) {
    return { kind: "created", channelId, categoryError: null, unsynced: false, ...settings };
  }
  const neighbors = scopedChannelMoveToCategoryNeighbors(
    categoryChannelIds(spaceId, state.categoryId),
    channelId,
  );
  const moved = syncWithCategory
    ? await moveAndSyncScopedChannelAction(scopedSpaceQueryStore, spaceId, channelId, state.categoryId, neighbors)
    : await moveScopedChannelAction(scopedSpaceQueryStore, spaceId, channelId, state.categoryId, neighbors);
  return {
    kind: "created",
    channelId,
    ...settings,
    unsynced: syncWithCategory && moved.ok && "synced" in moved && !moved.synced,
    categoryError: moved.ok
      ? null
      : messages.createForms.categorySaveFailed(text.errorMessage(moved.errorCode)),
  };
}
