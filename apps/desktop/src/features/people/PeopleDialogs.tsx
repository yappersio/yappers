import { LoaderCircle, Send, X } from "lucide-react";
import { useRef, useState, type FormEvent } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";

interface DialogStateProps {
  busy: boolean;
  errorCode: string | null;
  onClose(): void;
}

export function PacketComposeDialog({
  contact,
  busy,
  errorCode,
  onClose,
  onSubmit,
}: DialogStateProps & {
  contact: ContactSnapshot;
  onSubmit(message: string): Promise<void>;
}) {
  const { messages } = useI18n();
  const [message, setMessage] = useState("");
  const dialog = useRef<HTMLElement>(null);
  const name = contact.profile?.displayName ?? shortId(contact.accountId);
  useModalKeyboard(dialog, onClose, busy);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (message.trim() !== "" && !busy) void onSubmit(message);
  }

  return (
    <div
      className="dialog-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <section
        ref={dialog}
        className="friend-dialog packet-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="packet-title"
      >
        <DialogHeader
          id="packet-title"
          title={name}
          subtitle={messages.people.sendMessage}
          busy={busy}
          onClose={onClose}
        />
        <form onSubmit={submit}>
          <label className="field">
            <span>{messages.people.message}</span>
            <textarea
              autoFocus
              value={message}
              onChange={(event) => setMessage(event.target.value)}
              maxLength={262_144}
            />
          </label>
          {errorCode !== null && (
            <p className="form-error">{messages.people.error(errorCode)}</p>
          )}
          <button
            className="primary-button"
            type="submit"
            disabled={busy || message.trim() === ""}
          >
            {busy ? (
              <LoaderCircle className="button-spinner" aria-hidden="true" size={17} />
            ) : (
              <Send aria-hidden="true" size={17} />
            )}
            {messages.people.send}
          </button>
        </form>
      </section>
    </div>
  );
}

export function AddFriendDialog({
  busy,
  errorCode,
  onClose,
  onSubmit,
}: DialogStateProps & {
  onSubmit(code: string): Promise<void>;
}) {
  const { messages } = useI18n();
  const [code, setCode] = useState("");
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, busy);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (code.trim() !== "" && !busy) void onSubmit(code);
  }

  return (
    <div
      className="dialog-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <section
        ref={dialog}
        className="friend-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="add-title"
      >
        <DialogHeader
          id="add-title"
          title={messages.people.addFriend}
          busy={busy}
          onClose={onClose}
        />
        <form onSubmit={submit}>
          <label className="field">
            <span>{messages.people.friendCode}</span>
            <input
              autoFocus
              value={code}
              onChange={(event) => setCode(event.target.value)}
              autoComplete="off"
              spellCheck={false}
              maxLength={172}
            />
          </label>
          {errorCode !== null && (
            <p className="form-error">{messages.people.error(errorCode)}</p>
          )}
          <button className="primary-button" type="submit" disabled={busy || code.trim() === ""}>
            {busy && (
              <LoaderCircle className="button-spinner" aria-hidden="true" size={17} />
            )}
            {messages.people.sendRequest}
          </button>
        </form>
      </section>
    </div>
  );
}

function DialogHeader({
  id,
  title,
  subtitle,
  busy,
  onClose,
}: {
  id: string;
  title: string;
  subtitle?: string;
  busy: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  return (
    <div className="dialog-title-row">
      <div>
        <h2 id={id}>{title}</h2>
        {subtitle !== undefined && <span>{subtitle}</span>}
      </div>
      <button
        className="icon-button compact-icon-button"
        type="button"
        onClick={onClose}
        aria-label={messages.common.close}
        title={messages.common.close}
        disabled={busy}
      >
        <X aria-hidden="true" size={18} />
      </button>
    </div>
  );
}
