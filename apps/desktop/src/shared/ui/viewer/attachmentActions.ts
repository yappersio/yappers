import type { MessageCatalog } from "../../../i18n/types";
import type { Locale } from "../../../i18n/locale";
import { revealSavedAttachment } from "../../../bridge/attachmentSafetyBridge";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { attachmentMetadataKey, attachmentMetadataSnapshot, attachmentNeedsSaveConfirm, dangerousAttachmentName, visibleAttachmentName, type AttachmentSafety, type ExpectedAttachmentMetadata, inspectedAttachmentDangerous } from "../../files/attachmentSafety";
import type { Confirm } from "../overlay/useConfirm";
import { PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";

export type AttachmentSaveResult = { ok: true; destination: string | null } | { ok: false; message: string };
export interface AttachmentActionTarget { key: string; isCurrent(): boolean }
type SafetyCopy = MessageCatalog["viewer"]["safety"];

export function attachmentSaveError(code: string, fallback: string, text: SafetyCopy): string {
  return code === "attachment_protection_failed" ? text.protectionFailed : code === "attachment_save_intent_changed" ? text.targetChanged : fallback;
}

/** Current account is checked at the press, after inspection, at confirm and immediately before IPC. */
export function attachmentAccountIsCurrent(accountId: string): boolean {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId;
}

export async function readAttachmentSafety(source: ViewerSource): Promise<AttachmentSafety | null> {
  if (source.inspectSafety === undefined) return null;
  try { return await source.inspectSafety(); } catch { return null; }
}

export async function saveAttachmentSafely(options: {
  source: ViewerSource;
  confirm: Confirm;
  text: SafetyCopy;
  previewUnavailable?: boolean;
  /** G6: the file is handed to another app (a phone's "open with"): a mismatch asks as a danger. */
  handoff?: boolean;
  save(expected: ExpectedAttachmentMetadata, safety: AttachmentSafety | null): Promise<AttachmentSaveResult>;
  target?: AttachmentActionTarget;
}): Promise<AttachmentSaveResult> {
  const { source, confirm, text, save } = options;
  const expected = attachmentMetadataSnapshot(source);
  const descriptorKey = attachmentMetadataKey(expected);
  const snapshot = { ...source, fileName: expected.fileName, mediaType: expected.mediaType, sizeBytes: expected.plaintextBytes };
  const target = options.target ?? source.actionTarget;
  const current = () => target?.isCurrent() !== false && attachmentMetadataKey(source) === descriptorKey;
  if (!current()) return { ok: false, message: text.targetChanged };
  const safety = await readAttachmentSafety(snapshot);
  if (!current()) return { ok: false, message: text.targetChanged };
  const dangerous = inspectedAttachmentDangerous(expected.fileName, safety) ||
    (options.handoff === true && safety?.mismatch === true);
  const run = async (): Promise<AttachmentSaveResult> => {
    if (!current()) return { ok: false, message: text.targetChanged };
    const result = await save(expected, safety);
    return current() ? result : { ok: false, message: text.targetChanged };
  };
  if (!attachmentNeedsSaveConfirm(expected.fileName, expected.mediaType, safety,
    options.previewUnavailable === true || expected.plaintextBytes > PREVIEW_MAX_BYTES)) return run();
  const answer = await confirm<AttachmentSaveResult>({
    title: text.saveTitle(visibleAttachmentName(expected.fileName), snapshot.senderName ?? text.sender),
    description: [safety?.mismatch ? text.mismatch : "", safety?.archiveRisky ? text.archiveRisky : "",
      dangerous ? text.dangerTrust : text.trust].filter(Boolean).join(" "),
    confirmLabel: text.confirmSave,
    tone: dangerous ? "danger" : "neutral",
    initialFocus: "cancel",
    ...(target === undefined ? {} : { target: { ...target, invalidatedMessage: text.targetChanged } }),
    action: async (signal) => {
      if (signal.aborted || !current()) return { ok: false, message: text.targetChanged };
      const result = await run();
      return result.ok ? { ok: true, value: result } : result;
    },
  });
  if (!current()) return { ok: false, message: text.targetChanged };
  return answer.status === "confirmed" ? answer.value ?? { ok: true, destination: null } : { ok: true, destination: null };
}

export async function revealAttachmentSafely(options: {
  source: ViewerSource; destination: string; confirm: Confirm; text: SafetyCopy; dangerous: boolean;
  target?: AttachmentActionTarget;
  reveal?(destination: string): Promise<void>;
  locale?: Locale;
  onFailure?(message: string): void;
}): Promise<boolean | null> {
  const { source, destination, text } = options;
  const target = options.target ?? source.actionTarget;
  const current = () => target?.isCurrent() !== false;
  const run = async () => {
    if (!current()) return { ok: false as const, message: text.targetChanged };
    try { await (options.reveal ?? revealSavedAttachment)(destination); }
    catch { return { ok: false as const, message: text.revealFailed }; }
    return current() ? { ok: true as const } : { ok: false as const, message: text.targetChanged };
  };
  if (!current()) return false;
  if (!options.dangerous) {
    const result = await run();
    if (!result.ok) options.onFailure?.(result.message);
    return result.ok;
  }
  const answer = await options.confirm({
    title: text.revealTitle(visibleAttachmentName(source.fileName), source.senderName ?? text.sender),
    description: text.dangerTrust, confirmLabel: text.reveal, tone: "danger", initialFocus: "cancel",
    ...(target === undefined ? {} : { target: { ...target, invalidatedMessage: text.targetChanged } }),
    action: run,
  });
  return answer.status === "confirmed" ? true : null;
}
