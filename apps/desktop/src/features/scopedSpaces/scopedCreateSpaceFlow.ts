// The Create Space form's steps (test round 1, plan slices T15 and F), pure
// apart from the three actions they call: the name, who can join (three
// cards, Invite only by default) and an optional icon. The Space is made
// first. A choice other than the default and the icon follow as their own
// commands, so a failure in either shows at its field while the Space, which
// exists by then, still opens; another press of the form's button repeats
// only the steps that are still owed.

import type { ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";

import { encodeScopedSpaceAvatar, setScopedSpaceAvatarAction } from "./scopedAvatarActions";
import { createScopedSpaceAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { setScopedJoinPolicyAction } from "./scopedSpaceSettingsActions";

/** Who can join a new Space, in the order the cards show them. */
export const SCOPED_ADMISSIONS: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

/**
 * What every new Space starts with (the host's create sets it too): people ask to join, by an
 * invite or by the Space's code or link, so every new Space can be shared by a code (owner
 * 2026-12-04). Invite-only takes no code at all.
 */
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
  admission: ScopedJoinPolicy;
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
  admissionError: string | null;
  /** The Space, once it exists. */
  created: CreateSpaceProgress | null;
}

export const CREATE_SPACE_START: CreateSpaceState = {
  name: "",
  admission: DEFAULT_ADMISSION,
  icon: null,
  nameError: null,
  iconError: null,
  admissionError: null,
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
      admissionError: string | null;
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
      return { ...state, admission: action.value, admissionError: null };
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
        admissionError: action.admissionError,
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
      admissionError: string | null;
      iconError: string | null;
    };

/**
 * Makes the Space when it does not exist yet, then the steps still owed: the
 * chosen admission, when it is not what the Space holds (so the default costs
 * no command), and the chosen icon, when it is not set.
 */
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
    const made = await createScopedSpaceAction(scopedSpaceQueryStore, state.name.trim());
    if (!made.ok) return { kind: "failed", message: text.errorMessage(made.errorCode) };
    progress = { spaceId: made.spaceId, admission: DEFAULT_ADMISSION, iconSet: false };
    defaultChannelsErrorCode = made.defaultChannelsErrorCode;
  }

  let admissionError: string | null = null;
  if (state.admission !== progress.admission) {
    const set = await setScopedJoinPolicyAction(progress.spaceId, state.admission);
    if (set.ok) {
      progress = { ...progress, admission: state.admission };
    } else {
      admissionError = form.admissionSaveFailed(text.errorMessage(set.errorCode));
    }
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
  return { kind: "created", progress, defaultChannelsErrorCode, admissionError, iconError };
}
