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
  scopedCancelAttachmentWait,
  scopedExportAttachment,
  scopedFetchAttachment,
} from "../../bridge/scopedAttachmentsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";
import { saveMobileExport } from "../../shared/platform/mobileAttachmentActions";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../shared/files/attachmentSafety";

/**
 * `waiting`: no holder could serve the file, which now waits for one (the backend fetches it on
 * its own and the card reads `waiting`); not a failure.
 */
export type ScopedAttachmentDownloadResult = { ok: true; waiting: boolean } | { ok: false; errorCode: string };

export async function downloadScopedAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
  purpose: AttachmentFetchPurpose,
  expected: ExpectedAttachmentMetadata,
): Promise<ScopedAttachmentDownloadResult> {
  const metadata = attachmentMetadataSnapshot(expected);
  try {
    const response = await scopedFetchAttachment(spaceId, channelId, createOperationId, originOperationId, purpose, metadata);
    if (purpose === "manual" && !response.waiting) uiSound("transferDone");
    return { ok: true, waiting: response.waiting };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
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
