import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
import { currentSessions } from "../../state/session/currentSession";
// Thin, directly-testable wrappers around `scopedFetchAttachment`/
// `scopedExportAttachment` for `ScopedMessageAttachmentView.tsx` (ADR 0055
// plan slice S7b2d, brief item 3). The two bridge functions themselves are
// already exhaustively argument/shape tested in
// `scopedAttachmentsBridge.test.ts` (S7b2a); what is untested without this
// file is whether the *component* passes the right ids through to them --
// this codebase's component tests render with `renderToStaticMarkup`
// (`ScopedMemberPanel.test.tsx`, `ScopedSpacesRoute.test.tsx`), which never
// processes a click, so that pass-through is only directly testable as a
// plain function call, the same reasoning `scopedAttachmentActions.ts`'s
// own doc gives for the composer's pick/remove/discard/send.

import {
  SCOPED_FETCH_CANCELLED_CODE,
  scopedCancelAttachmentFetch,
  scopedCancelAttachmentWait,
  scopedExportAttachment,
  scopedFetchAttachment,
  scopedRetryAttachmentWait,
} from "../../bridge/scopedAttachmentsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";
import { saveMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";

/**
 * `waiting`: no holder could serve the file, which now waits for one (the backend fetches it on
 * its own and the card reads `waiting`); not a failure.
 */
export type ScopedAttachmentDownloadResult =
  | { ok: true; waiting: boolean }
  // `cancelled`: the reader stopped the fetch; no failure to show.
  | { ok: false; errorCode: string; cancelled?: true };

export async function downloadScopedAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
  purpose: AttachmentFetchPurpose,
  expected: ExpectedAttachmentMetadata,
): Promise<ScopedAttachmentDownloadResult> {
  const metadata = attachmentMetadataSnapshot(expected);
  const session = currentSessions.getSnapshot();
  try {
    const response = await scopedFetchAttachment(spaceId, channelId, createOperationId, originOperationId, purpose, metadata);
    if (purpose === "manual" && !response.waiting) uiSound("transferDone");
    if (session?.current() && !response.waiting && metadata.plaintextBytes >= 10 * 1024 * 1024) publishInboxEvent(session.accountId, {
      id: `download:${originOperationId}:done`, kind: "downloadComplete", at: Date.now(), actor: "", context: metadata.fileName,
      source: { type: "status", key: `download:${originOperationId}`, route: `/spaces/${spaceId}/channels/${channelId}` }, ext: {},
    });
    return { ok: true, waiting: response.waiting };
  } catch (error) {
    const errorCode = commandErrorCode(error);
    if (errorCode === SCOPED_FETCH_CANCELLED_CODE) return { ok: false, errorCode, cancelled: true };
    if (session?.current() && metadata.plaintextBytes >= 10 * 1024 * 1024) publishInboxEvent(session.accountId, {
      id: `download:${originOperationId}:failed`, kind: "downloadFailed", at: Date.now(), actor: "", context: metadata.fileName,
      source: { type: "status", key: `download:${originOperationId}`, route: `/spaces/${spaceId}/channels/${channelId}` }, ext: {},
    });
    return { ok: false, errorCode };
  }
}

export type ScopedAttachmentCancelWaitResult = { ok: true } | { ok: false; errorCode: string };

/** Ends a file's wait for a holder; it was fetched or given up meanwhile when nothing waited. */
export async function cancelScopedAttachmentWait(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<ScopedAttachmentCancelWaitResult> {
  try {
    await scopedCancelAttachmentWait(spaceId, channelId, originOperationId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Stops a Space file's running fetch; the fetch itself then settles as cancelled. */
export async function cancelScopedAttachmentFetch(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<ScopedAttachmentCancelWaitResult> {
  try {
    await scopedCancelAttachmentFetch(spaceId, channelId, originOperationId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export type ScopedAttachmentRetryWaitResult =
  | { ok: true; retried: boolean }
  | { ok: false; errorCode: string };

/** #212: tries a file that waits for a holder again now, resuming from the bytes already here. */
export async function retryScopedAttachmentWait(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<ScopedAttachmentRetryWaitResult> {
  try {
    return { ok: true, retried: await scopedRetryAttachmentWait(spaceId, channelId, originOperationId) };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export type ScopedAttachmentSaveResult =
  | { ok: true; destination: string | null }
  | { ok: false; errorCode: string };

/** `destination: null` means the user cancelled the native folder picker -- not a failure. */
export async function saveScopedAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
  expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean = () => true,
): Promise<ScopedAttachmentSaveResult> {
  try {
    const response = await saveMobileExport(() => scopedExportAttachment(spaceId, channelId, createOperationId, originOperationId, expected), expected, isCurrent);
    return { ok: true, destination: response === null ? null : response.destination };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
