import type { MessageCatalog } from "../../../i18n/types";
import type { Locale } from "../../../i18n/locale";
import { commandErrorMessage } from "../../../i18n/commandErrors";
import { commandErrorCode } from "../../../bridge/commandErrors";
import { revealSavedAttachment } from "../../../bridge/attachmentSafetyBridge";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { attachmentMetadataKey, attachmentMetadataSnapshot, attachmentNeedsSaveConfirm, dangerousAttachmentName, visibleAttachmentName, type AttachmentSafety, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import type { Confirm } from "../overlay/useConfirm";
import { PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";

export type AttachmentSaveResult = { ok: true; destination: string | null } | { ok: false; message: string };
export interface AttachmentActionTarget { key: string; isCurrent(): boolean }
type SafetyCopy = MessageCatalog["viewer"]["safety"];
/** Received exports keep the source-trust reminder even when inspected media needs no confirmation. */
export function attachmentSavedNotice(saved: string, trust: string, received: boolean): string {
  return received ? `${saved}. ${trust}` : saved;
}

export function attachmentSaveError(_code: string, fallback: string, _text: SafetyCopy): string {
  return fallback;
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
  save(expected: ExpectedAttachmentMetadata): Promise<AttachmentSaveResult>;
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
  const dangerous = dangerousAttachmentName(expected.fileName) || safety?.dangerous === true;
  const run = async (): Promise<AttachmentSaveResult> => {
    if (!current()) return { ok: false, message: text.targetChanged };
    const result = await save(expected);
    return current() ? result : { ok: false, message: text.targetChanged };
  };
  if (!attachmentNeedsSaveConfirm(expected.fileName, expected.mediaType, safety,
    options.previewUnavailable === true || expected.plaintextBytes > PREVIEW_MAX_BYTES)) return run();
  const answer = await confirm<AttachmentSaveResult>({
    title: text.saveTitle(visibleAttachmentName(expected.fileName), snapshot.senderName ?? text.sender),
    description: [safety?.mismatch ? text.mismatch : "", dangerous ? text.dangerTrust : text.trust].filter(Boolean).join(" "),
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
    catch (error) { return { ok: false as const, message: commandErrorMessage(options.locale ?? "en", commandErrorCode(error)) }; }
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
