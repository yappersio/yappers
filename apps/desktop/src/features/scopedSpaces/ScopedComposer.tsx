import { Paperclip, Send } from "lucide-react";
import { useEffect, useId, useState, type FormEvent } from "react";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedAttachmentSelectionChips } from "./ScopedAttachmentSelectionChips";
import {
  discardScopedAttachmentSelection,
  isScopedAttachmentSelectionAbsent,
  pickScopedAttachments,
  removeScopedAttachmentFile,
  sendScopedAttachmentsAction,
} from "./scopedAttachmentActions";
import { sendScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * Sends text and/or attachments for the selected channel (ADR 0055 plan
 * slice S7b2b, brief item 5; attachments added in S7b2d, brief item 2).
 * Never renders a draft or a picked file into the timeline itself -- both
 * `sendScopedMessageAction` and `sendScopedAttachmentsAction`
 * (`scopedAttachmentActions.ts`, which also owns pick/remove/discard) only
 * report success once the backend has confirmed it and, for a send, the
 * store has refetched the page that now contains it; this component only
 * ever applies their results to its own local state.
 *
 * Attachment selection state is local to this component instance, not the
 * multi-target session/ownership model `features/spaces/SpaceComposer.tsx`
 * uses for its Canvas-style multi-panel composer -- this composer has
 * exactly one live target (`spaceId`/`channelId`) at a time, so the reset
 * effect below (drop any selection when the channel changes) is enough to
 * keep a stale, wrongly-scoped selection from ever being sent to a
 * different channel than the one it was picked for.
 *
 * ADR 0055 plan slice S36c: in a channel the local account reads only
 * (`readOnly`, its channel summary's `read_only` mode) every control is
 * disabled and a short note says why, instead of a send the backend would
 * refuse.
 */
export function ScopedComposer({
  spaceId,
  channelId,
  channelName,
  readOnly,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  readOnly: boolean;
}) {
  const { messages } = useI18n();
  const readOnlyNoteId = useId();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selection, setSelection] = useState<SpaceAttachmentSelection | null>(null);
  const [picking, setPicking] = useState(false);
  const [removingIndex, setRemovingIndex] = useState<number | null>(null);
  const [discarding, setDiscarding] = useState(false);
  const disableComposer = readOnly || sending || picking || removingIndex !== null || discarding;

  useEffect(() => {
    setSelection(null);
    setError(null);
  }, [spaceId, channelId]);

  async function pickAttachments() {
    if (disableComposer) return;
    setPicking(true);
    setError(null);
    const result = await pickScopedAttachments(spaceId, channelId);
    setPicking(false);
    if (result.errorCode !== null) {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    if (result.selection !== null) setSelection(result.selection);
  }

  async function removeFile(index: number) {
    if (disableComposer || selection === null) return;
    setRemovingIndex(index);
    setError(null);
    const result = await removeScopedAttachmentFile(spaceId, channelId, selection, index);
    setRemovingIndex(null);
    setSelection(result.selection);
    if (result.errorCode !== null) setError(messages.scopedSpaces.errorMessage(result.errorCode));
  }

  async function discardSelection() {
    if (disableComposer || selection === null) return;
    setDiscarding(true);
    setError(null);
    const result = await discardScopedAttachmentSelection(spaceId, channelId, selection);
    setDiscarding(false);
    setSelection(result.selection);
    if (result.errorCode !== null) setError(messages.scopedSpaces.errorMessage(result.errorCode));
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = text.trim();
    if (disableComposer || (trimmed.length === 0 && selection === null)) return;
    setSending(true);
    setError(null);
    const result =
      selection === null
        ? await sendScopedMessageAction(scopedSpaceQueryStore, spaceId, channelId, trimmed)
        : await sendScopedAttachmentsAction(
            scopedSpaceQueryStore,
            spaceId,
            channelId,
            trimmed.length > 0 ? trimmed : null,
            selection,
          );
    setSending(false);
    if (!result.ok) {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      if (selection !== null && isScopedAttachmentSelectionAbsent(result.errorCode)) {
        setSelection(null);
      }
      return;
    }
    setText("");
    setSelection(null);
  }

  return (
    <form
      className="scoped-composer"
      data-read-only={readOnly ? "true" : undefined}
      onSubmit={(event) => void handleSubmit(event)}
    >
      {readOnly && (
        <p id={readOnlyNoteId} className="scoped-composer-read-only">
          {messages.scopedSpaces.readOnlyChannelNote}
        </p>
      )}
      {error !== null && (
        <p className="scoped-composer-error" role="alert">
          {error}
        </p>
      )}
      <ScopedAttachmentSelectionChips
        selection={selection}
        disabled={disableComposer}
        removingIndex={removingIndex}
        discarding={discarding}
        onRemove={(index) => void removeFile(index)}
        onDiscard={() => void discardSelection()}
      />
      <div className="scoped-composer-row">
        <HubButton
          type="button"
          variant="quiet"
          busy={picking}
          disabled={disableComposer}
          onClick={() => void pickAttachments()}
        >
          <Paperclip aria-hidden="true" size={15} />
          <span className="hub-visually-hidden">
            {picking ? messages.scopedSpaces.choosingFiles : messages.scopedSpaces.attachFiles}
          </span>
        </HubButton>
        <label className="scoped-composer-field">
          <span className="hub-visually-hidden">
            {messages.scopedSpaces.composerPlaceholder(channelName)}
          </span>
          <input
            type="text"
            value={text}
            disabled={disableComposer}
            aria-describedby={readOnly ? readOnlyNoteId : undefined}
            maxLength={4000}
            placeholder={messages.scopedSpaces.composerPlaceholder(channelName)}
            onChange={(event) => setText(event.target.value)}
          />
        </label>
        <HubButton
          type="submit"
          variant="primary"
          busy={sending}
          disabled={disableComposer || (text.trim().length === 0 && selection === null)}
        >
          <Send aria-hidden="true" size={15} />
          {sending ? messages.scopedSpaces.sending : messages.scopedSpaces.send}
        </HubButton>
      </div>
    </form>
  );
}
