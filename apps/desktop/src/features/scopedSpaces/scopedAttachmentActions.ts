// Attachment-selection orchestration for the scoped composer (ADR 0055
// plan slice S7b2d, brief item 2): pick/remove/discard reuse the legacy,
// protocol-agnostic `pickSpaceAttachments`/`removeSpaceAttachmentSelectionFile`/
// `discardSpaceAttachmentSelection` wrappers (`src/bridge/backend.ts`), and
// `sendScopedAttachmentsAction` sends through the `scoped_send_attachments`
// command -- kept out of `scopedSpaceActions.ts` rather than added to it,
// matching this slice's own "make minimal edits to the five named
// components, put new logic in new files" instruction.
//
// Pulled out of `ScopedComposer.tsx` as plain async functions -- not
// component closures -- for the same reason every other scoped mutation in
// this feature already is (`scopedSpaceActions.ts`'s own doc: "Callers
// track their own local pending/error UI state around the returned
// result"): this codebase's own component tests
// (`ScopedMemberPanel.test.tsx`, `ScopedSpacesRoute.test.tsx`) render with
// `renderToStaticMarkup`, which never processes an event handler or a state
// update, so a multi-step flow like "attach, remove one file, send" is only
// testable when its decision logic lives outside any component at all.
// `ScopedComposer.tsx` itself stays a thin `useState` + these four calls.

import {
  discardSpaceAttachmentSelection,
  pickSpaceAttachments,
  removeSpaceAttachmentSelectionFile,
  type SpaceAttachmentSelection,
} from "../../bridge/backend";
import { scopedSendAttachments } from "../../bridge/scopedAttachmentsBridge";
import { outgoingVideoPosters } from "../attachments/outgoingVideoPosters";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The two picker/selection error codes that mean the backend has already dropped the selection on its own (expired, or already invalid/gone) -- see `state/attachment_selections.rs`'s own `map_attachment_selection_error`. Once confirmed, callers stop offering the stale selection back to the user rather than letting a retry fail identically every time. */
const SCOPED_ATTACHMENT_SELECTION_ABSENT_CODES = new Set([
  "space_attachment_selection_expired",
  "space_attachment_selection_invalid",
]);

export function isScopedAttachmentSelectionAbsent(code: string): boolean {
  return SCOPED_ATTACHMENT_SELECTION_ABSENT_CODES.has(code);
}

export interface ScopedAttachmentSelectionResult {
  /** `null` after a user cancellation (pick), a confirmed-gone selection, or the last file being removed -- never optimistic, always exactly what the backend just confirmed. */
  selection: SpaceAttachmentSelection | null;
  errorCode: string | null;
}

/** `selection: null, errorCode: null` means the user cancelled the native picker -- not a failure. */
export async function pickScopedAttachments(
  spaceId: string,
  channelId: string,
): Promise<ScopedAttachmentSelectionResult> {
  try {
    const picked = await pickSpaceAttachments(spaceId, channelId);
    return { selection: picked, errorCode: null };
  } catch (error) {
    return { selection: null, errorCode: commandErrorCode(error) };
  }
}

/** Honors `selection`'s own `generation` (the backend rejects a stale one) -- see `removeSpaceAttachmentSelectionFile`'s own doc in `backend.ts`. On a failure that does not confirm the selection is gone, `selection` itself is returned unchanged so the caller keeps showing it. */
export async function removeScopedAttachmentFile(
  spaceId: string,
  channelId: string,
  selection: SpaceAttachmentSelection,
  index: number,
): Promise<ScopedAttachmentSelectionResult> {
  try {
    const response = await removeSpaceAttachmentSelectionFile(spaceId, channelId, selection, index);
    return { selection: response.selection, errorCode: null };
  } catch (error) {
    const code = commandErrorCode(error);
    return { selection: isScopedAttachmentSelectionAbsent(code) ? null : selection, errorCode: code };
  }
}

export async function discardScopedAttachmentSelection(
  spaceId: string,
  channelId: string,
  selection: SpaceAttachmentSelection,
): Promise<ScopedAttachmentSelectionResult> {
  try {
    const response = await discardSpaceAttachmentSelection(spaceId, channelId, selection.selectionToken);
    if (response.discarded) return { selection: null, errorCode: null };
    return { selection, errorCode: "backend_unavailable" };
  } catch (error) {
    const code = commandErrorCode(error);
    return { selection: isScopedAttachmentSelectionAbsent(code) ? null : selection, errorCode: code };
  }
}

export type ScopedSendAttachmentsResult =
  | { ok: true }
  | { ok: false; errorCode: string; selectionGone: boolean };

/**
 * `text` is `null` for an attachment-only message (brief: "A message may be
 * attachment-only (empty text)"). Builds the `ScopedAttachmentSelectionRef`
 * from `selection`'s own current `selectionToken`/`generation` -- always
 * whatever the caller's own local state holds *now* (e.g. after a file was
 * removed), never a value captured earlier. On failure, `selectionGone`
 * tells the caller whether the backend has already dropped the selection
 * (brief: "A failed send keeps the selection ... so the user can retry")
 * -- only when it is `false` should the caller keep offering `selection`
 * back to the user; a successful send always means the caller clears it,
 * since a successful `scoped_send_attachments` call consumes the selection
 * server-side. `replyTo`, the create operation id of a message of the channel, makes it an
 * answer (test round 1, T20); `mentions`, the accounts the mention picker picked, are told of
 * it as a text send tells them (FE-03).
 */
export async function sendScopedAttachmentsAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  text: string | null,
  selection: SpaceAttachmentSelection,
  replyTo: string | null = null,
  mentions: readonly string[] = [],
  references: readonly import("../../state/sendIntents").SpaceReference[] = [],
  allowUnstripped = false,
  thread: string | null = null,
  live: () => boolean = () => true,
): Promise<ScopedSendAttachmentsResult> {
  try {
    const videoPosters = await outgoingVideoPosters(
      { kind: "spaceChannel", spaceId, channelId },
      selection,
      selection.files,
      undefined,
      live,
    );
    await scopedSendAttachments(
      spaceId,
      channelId,
      text,
      {
        selectionToken: selection.selectionToken,
        generation: selection.generation,
        ...(allowUnstripped ? { allowUnstripped: true as const } : {}),
      },
      replyTo,
      mentions,
      references,
      thread,
      false,
      videoPosters,
    );
    await loadScopedChannelMessages(store, spaceId, channelId);
    uiSound("transferDone");
    return { ok: true };
  } catch (error) {
    const code = commandErrorCode(error);
    return { ok: false, errorCode: code, selectionGone: isScopedAttachmentSelectionAbsent(code) };
  }
}
