// The name and admission are created together. Only an optional icon can need a retry.

import type { ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";

import { encodeScopedSpaceAvatar, setScopedSpaceAvatarAction } from "./scopedAvatarActions";
import { createScopedSpaceAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Who can join a new Space, in the order the cards show them. */
export const SCOPED_ADMISSIONS: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

/** The preselected card in both Space creation forms. */
export const DEFAULT_ADMISSION: ScopedJoinPolicy = "approval";

/** A Space name is at most this many UTF-8 bytes on the wire (`ROOM_NAME_BYTES`). */
export const SPACE_NAME_MAX_BYTES = 128;

/** The name field's error line, else `null`: a Space needs a name, and one that fits the wire. */
export function spaceNameError(name: string, messages: MessageCatalog): string | null {
  const trimmed = name.trim();
  if (trimmed.length === 0) return messages.scopedSpaces.spaceNameRequired;
  if (new TextEncoder().encode(trimmed).length > SPACE_NAME_MAX_BYTES) {
    return messages.createForms.nameTooLong;
  }
  return null;
}

/** The icon picked for the new Space: the file the form previews, and its upload encoding. */
export interface SpaceIconChoice {
  file: File;
  avatarBase64: string;
}

/**
 * The icon the crop dialog prepared (test round 1, T9), as the form keeps it: a file to preview and
 * the upload encoding the Space settings' icon editor writes. `null` when the backend would not
 * take it (a PNG or JPEG of at most 512 KiB), which the crop's spec keeps from happening.
 */
export function spaceIconChoice(photo: EncodedPhoto): SpaceIconChoice | null {
  const encoding = encodeScopedSpaceAvatar(photo.bytes, photo.mediaType);
  if (encoding.kind !== "valid") return null;
  const extension = photo.mediaType === "image/png" ? "png" : "jpg";
  const file = new File([photo.bytes], `icon.${extension}`, { type: photo.mediaType });
  return { file, avatarBase64: encoding.avatarBase64 };
}

/** What the new Space holds so far, as far as this form knows. */
export interface CreateSpaceProgress {
  spaceId: string;
  /** The chosen icon is set on the Space. */
  iconSet: boolean;
}

/** What the create-Space form holds while it is open. */
export interface CreateSpaceState {
  name: string;
  admission: ScopedJoinPolicy;
  icon: SpaceIconChoice | null;
  nameError: string | null;
  iconError: string | null;
  /** The Space, once it exists. */
  created: CreateSpaceProgress | null;
}

export const CREATE_SPACE_START: CreateSpaceState = {
  name: "",
  admission: DEFAULT_ADMISSION,
  icon: null,
  nameError: null,
  iconError: null,
  created: null,
};

export type CreateSpaceAction =
  | { kind: "open" }
  | { kind: "name"; value: string }
  | { kind: "nameError"; message: string }
  | { kind: "admission"; value: ScopedJoinPolicy }
  | { kind: "icon"; icon: SpaceIconChoice }
  | { kind: "iconRemoved" }
  | {
      kind: "created";
      progress: CreateSpaceProgress;
      iconError: string | null;
    };

/**
 * The form's steps (pure): each opening starts empty; typing clears the
 * field's error; the name is locked once the Space exists, and so is an icon
 * that is set.
 */
export function createSpaceReducer(
  state: CreateSpaceState,
  action: CreateSpaceAction,
): CreateSpaceState {
  switch (action.kind) {
    case "open":
      return CREATE_SPACE_START;
    case "name":
      return state.created === null ? { ...state, name: action.value, nameError: null } : state;
    case "nameError":
      return { ...state, nameError: action.message };
    case "admission":
      return state.created === null ? { ...state, admission: action.value } : state;
    case "icon":
      return state.created?.iconSet === true
        ? state
        : { ...state, icon: action.icon, iconError: null };
    case "iconRemoved":
      return state.created?.iconSet === true ? state : { ...state, icon: null, iconError: null };
    case "created":
      return {
        ...state,
        created: action.progress,
        nameError: null,
        iconError: action.iconError,
      };
  }
}

/** What one press of the form's button came to. */
export type CreateSpaceAttempt =
  /** The name cannot be sent: the name field's own line. */
  | { kind: "nameError"; message: string }
  /** No Space was made: the dialog's feedback line. */
  | { kind: "failed"; message: string }
  /** The Space exists; a step that failed carries its field's error line. */
  | {
      kind: "created";
      progress: CreateSpaceProgress;
      /** Why the Space lacks its first channels; only the press that made the Space reports it. */
      defaultChannelsErrorCode: string | null;
      iconError: string | null;
    };

/** A retry after creation saves only the icon. */
export async function attemptCreateSpace(
  state: CreateSpaceState,
  messages: MessageCatalog,
): Promise<CreateSpaceAttempt> {
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  let progress = state.created;
  let defaultChannelsErrorCode: string | null = null;
  if (progress === null) {
    const nameError = spaceNameError(state.name, messages);
    if (nameError !== null) return { kind: "nameError", message: nameError };
    const made = await createScopedSpaceAction(scopedSpaceQueryStore, state.name.trim(), state.admission);
    if (!made.ok) return { kind: "failed", message: text.errorMessage(made.errorCode) };
    progress = { spaceId: made.spaceId, iconSet: false };
    defaultChannelsErrorCode = made.defaultChannelsErrorCode;
  }

  let iconError: string | null = null;
  if (state.icon !== null && !progress.iconSet) {
    const set = await setScopedSpaceAvatarAction(
      scopedSpaceQueryStore,
      progress.spaceId,
      state.icon.avatarBase64,
    );
    if (set.ok) {
      progress = { ...progress, iconSet: true };
    } else {
      iconError = form.iconSaveFailed(text.errorMessage(set.errorCode));
    }
  }
  return { kind: "created", progress, defaultChannelsErrorCode, iconError };
}
