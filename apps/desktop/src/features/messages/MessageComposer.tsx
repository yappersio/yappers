import { useEffect, useMemo, useState } from "react";

import { DM_ATTACHMENTS_TEXT_BYTES } from "../../bridge/dmAttachmentsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { COMPOSER_GLYPHS } from "../scopedSpaces/ScopedComposer";
import { ChatSecurityNote, type ChatSecurityWording } from "../scopedSpaces/ChatSecurityNote";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubComposer, type ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { utf8Length } from "../../shared/ui/composite/sendMorphModel";
import { AttachmentTray } from "../../shared/ui/viewer/AttachmentTray";
import { TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import { directSendKey, directSendQueue } from "./directSendQueue";
import { dmTray, useDmTray } from "./dmTrayStore";
import { encodeMessageDraft, MESSAGE_TEXT_MAX_BYTES } from "./messagesModel";

/** Drafts per conversation for this session, oldest first (bounded). */
const DRAFTS = 100;
const drafts = new Map<string, string>();

function keepDraft(key: string, value: string): void {
  drafts.delete(key);
  if (value.length === 0) return;
  drafts.set(key, value);
  if (drafts.size <= DRAFTS) return;
  const oldest = drafts.keys().next().value;
  if (oldest !== undefined) drafts.delete(oldest);
}

/**
 * The direct-message composer over P1E's `HubComposer` (design-system
 * 6.50, 10.9): the UTF-8 byte counter "n / 16,384" in the reserved footer,
 * the too-large note in the feedback strip. Nothing the reader types is
 * ever lost (MC3 finding F2): a message goes to the conversation's send
 * queue (`directSendQueue.ts`) and the composer clears at once, never
 * read-only and never waiting; the queue sends in order, and the timeline
 * shows each message as a pending row (with Retry and Discard when it
 * failed) until the conversation holds it. The draft is kept per
 * conversation for the session. It sits in the Space composer's wrapper
 * (`space-composer`), so each look places and dresses it exactly as its
 * channel's. The encryption statement sits where each look writes it (the
 * typing line, the footer hint, or beside Send): the content is end-to-end
 * encrypted to the other person's devices.
 *
 * The attach button (test round 1, T29h) opens the native picker over the
 * conversation's tray (`dmTrayStore.ts`, which any other way of adding files
 * shares): the picked files show as the attachment tray, a file the send
 * would refuse is marked, and the caption then counts against 8,192 bytes
 * instead of 16,384. Send hands the files to the same queue as a message
 * whose text is their caption (it may be empty) and the composer clears at
 * once; the pending row lists the files until the conversation holds the
 * message.
 */
export function MessageComposer({
  accountId,
  peerAccountId,
  peerName,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const files = messages.dmFiles;
  const { effective } = useAppearance();
  const glyphs = COMPOSER_GLYPHS[effective.experience];
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const securityNote = useMemo<ChatSecurityWording>(
    () => ({
      statement: text.e2eeStatement,
      abbreviation: text.e2eeAbbreviation,
      tooltip: text.composerE2eeTooltip,
      bandDetail: text.composerE2eeBandDetail,
      footerDetail: text.composerE2eeFooterDetail,
    }),
    [text],
  );
  const key = directSendKey(accountId, peerAccountId);
  const target = useMemo(() => ({ accountId, peerAccountId }), [accountId, peerAccountId]);
  const tray = useDmTray(target);
  const [draft, setDraft] = useState(() => drafts.get(key) ?? "");
  const [draftKey, setDraftKey] = useState(key);
  // A note of this composer's own (the files the send would refuse), until the files change.
  const [notice, setNotice] = useState<string | null>(null);
  // Another conversation brings its own draft back.
  if (draftKey !== key) {
    setDraftKey(key);
    setDraft(drafts.get(key) ?? "");
    setNotice(null);
  }
  useEffect(() => keepDraft(draftKey, draft), [draft, draftKey]);
  useEffect(() => setNotice(null), [tray.selection]);

  const withFiles = tray.selection !== null;
  const limit = withFiles ? DM_ATTACHMENTS_TEXT_BYTES : MESSAGE_TEXT_MAX_BYTES;
  const tooLarge = utf8Length(draft) > limit;

  function submit() {
    if (withFiles) {
      if (tooLarge) return;
      const taken = dmTray.takeForSend(target);
      if (taken.kind === "unsendable") setNotice(messages.viewer.tray.fixBeforeSending);
      // "expired" shows through the tray's own error; "busy" is a removal that is still running.
      if (taken.kind !== "ready") return;
      // Queued and cleared at once, with the files: the next message can follow while this one is staged.
      directSendQueue.enqueue({ accountId, peerAccountId, files: taken.files }, draft.trim());
      setDraft("");
      if (TRACE_LATENCY) traceLatency("composer.submit", { length: draft.length, outcome: "queued", direct: true, files: true });
      return;
    }
    if (encodeMessageDraft(draft).kind === "invalid") return;
    // Queued and cleared at once: the next message can follow while this one sends.
    directSendQueue.enqueue({ accountId, peerAccountId }, draft);
    setDraft("");
    if (TRACE_LATENCY) traceLatency("composer.submit", { length: draft.length, outcome: "queued", direct: true });
  }

  const feedback: ComposerFeedback | null = tooLarge
    ? { tone: "danger", text: withFiles ? files.captionTooLarge : text.draftTooLarge }
    : notice !== null
      ? { tone: "danger", text: notice }
      : tray.errorCode !== null
        ? { tone: "danger", text: files.errorMessage(tray.errorCode) }
        : null;

  return (
    <div data-scope="space-composer" data-part="root">
      {/* The typing line's room where the look keeps one: no typing is shown (no evidence); its end holds Night's statement. */}
      <div data-scope="space-composer" data-part="typing">
        <ChatSecurityNote wording={securityNote} placement="band" />
      </div>
      <HubComposer
        value={draft}
        onValueChange={setDraft}
        onSubmit={submit}
        sendState="idle"
        readOnly={false}
        feedback={feedback}
        attachments={
          tray.selection === null ? null : (
            <AttachmentTray
              files={tray.selection.files.map((file) => ({
                fileName: file.fileName,
                sizeBytes: Number(file.sizeBytes),
              }))}
              disabled={tray.work !== null}
              removingIndex={tray.work?.kind === "removing" ? tray.work.index : null}
              clearing={tray.work?.kind === "clearing"}
              onRemove={(index) => void dmTray.remove(target, index)}
              onClear={() => void dmTray.clear(target)}
            />
          )
        }
        onAttach={() => void dmTray.pick(target)}
        attachBusy={tray.work?.kind === "picking"}
        maxLength={limit}
        counter={{ bytes: true }}
        attachIcon={glyphs?.attach}
        sendIcon={glyphs?.send}
        placeholder={text.composerPlaceholder(peerName)}
        label={text.composerLabel(peerName)}
        hint={
          <>
            <ChatSecurityNote wording={securityNote} placement="footer" />
            <span data-scope="space-composer" data-part="enter-hint">
              {text.enterToSend}
            </span>
          </>
        }
        labels={{
          send: text.send,
          saveEdit: text.send,
          sending: text.sending,
          sent: text.sent,
          retry: text.retrySend,
          attach: files.attachFiles,
          counter: (count, max) =>
            text.byteCount(numbers.format(count), numbers.format(max)),
        }}
      />
      <ChatSecurityNote wording={securityNote} placement="bar" />
    </div>
  );
}
