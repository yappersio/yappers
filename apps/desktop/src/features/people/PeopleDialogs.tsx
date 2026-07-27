import { BusyIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { QRCodeCanvas } from "qrcode.react";
import { useEffect, useRef, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  requestFriend,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { peopleSessionStore, usePeopleSessionStore } from "./peopleSessionStore";

interface DialogStateProps {
  busy: boolean;
  errorCode: string | null;
  onClose(): void;
}

export function FriendRequestModal({
  sessionId,
  accountId,
  displayName,
  onSnapshot,
  onClose,
  onInvalidTarget,
  initialCode = "",
  origin,
}: {
  sessionId: number;
  accountId: string;
  displayName: string | null;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
  onInvalidTarget(): void;
  initialCode?: string;
  origin?: string;
}) {
  const request = usePeopleSessionStore((state) => state.request);
  const activeGeneration = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (activeGeneration.current !== null) {
        peopleSessionStore
          .getState()
          .abandon(accountId, activeGeneration.current);
      }
    },
    [accountId],
  );

  useEffect(() => {
    if (displayName === null) onInvalidTarget();
  }, [displayName, onInvalidTarget]);

  if (displayName === null) return null;
  const requestDisplayName = displayName;

  async function submit(code: string) {
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    const session = peopleSessionStore.getState();
    const generation = session.begin(accountId);
    activeGeneration.current = generation;
    try {
      const response = await requestFriend(code, requestDisplayName);
      const current = peopleSessionStore.getState();
      if (!current.isCurrent(accountId, generation)) return;
      onSnapshot(response.snapshot);
      current.settle(accountId, generation, response);
      activeGeneration.current = null;
      operation.complete();
    } catch (error) {
      const current = peopleSessionStore.getState();
      if (!current.isCurrent(accountId, generation)) return;
      current.fail(accountId, generation, commandErrorCode(error));
      activeGeneration.current = null;
    } finally {
      operation.release();
    }
  }

  function close() {
    if (activeGeneration.current !== null) {
      peopleSessionStore
        .getState()
        .abandon(accountId, activeGeneration.current);
      activeGeneration.current = null;
    }
    onClose();
  }

  return (
    <AddFriendDialog
      busy={request.phase === "pending"}
      errorCode={request.phase === "failed" ? request.errorCode : null}
      onClose={close}
      onSubmit={submit}
      initialCode={initialCode}
      origin={origin}
    />
  );
}

export function FriendInviteQrDialog({
  friendInvite,
  onClose,
  origin,
}: {
  friendInvite: string;
  onClose(): void;
  origin?: string;
}) {
  const { messages } = useI18n();
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, false);
  return (
    <div
      className="dialog-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        ref={dialog}
        className="friend-code-qr"
        data-people-origin={origin}
        role="dialog"
        aria-modal="true"
        aria-labelledby="friend-code-qr-title"
        tabIndex={-1}
      >
        <div className="dialog-title-row">
          <h2 id="friend-code-qr-title">{messages.people.friendInviteQr}</h2>
          <button
            className="icon-button compact-icon-button"
            type="button"
            onClick={onClose}
            aria-label={messages.common.close}
            data-hub-initial-focus
          >
            <CloseIcon aria-hidden="true" size={18} />
          </button>
        </div>
        <div
          className="friend-code-qr-canvas"
          role="img"
          aria-label={messages.people.friendInviteQr}
        >
          <QRCodeCanvas
            value={friendInvite}
            size={320}
            level="L"
            marginSize={4}
            bgColor="#ffffff"
            fgColor="#111312"
          />
        </div>
        <p>{messages.people.friendInviteQrDetail}</p>
      </section>
    </div>
  );
}

export function AddFriendDialog({
  busy,
  errorCode,
  onClose,
  onSubmit,
  initialCode = "",
  origin,
}: DialogStateProps & {
  onSubmit(code: string): Promise<void>;
  initialCode?: string;
  origin?: string;
}) {
  const { messages } = useI18n();
  const [code, setCode] = useState(initialCode);
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, busy);

  function submit(event: FormEvent) {
    event.preventDefault();
    const submittedCode = code.trim();
    if (submittedCode === "" || busy) return;
    setCode("");
    void onSubmit(submittedCode);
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
        data-people-origin={origin}
        role="dialog"
        aria-modal="true"
        aria-labelledby="add-title"
        tabIndex={-1}
      >
        <DialogHeader
          id="add-title"
          title={messages.people.addFriend}
          busy={busy}
          onClose={onClose}
        />
        <form onSubmit={submit}>
          <label className="field">
            <span>{messages.people.friendInvite}</span>
            <input
              data-hub-initial-focus
              value={code}
              onChange={(event) => setCode(event.target.value)}
              autoComplete="off"
              spellCheck={false}
              maxLength={2_749}
            />
          </label>
          {errorCode !== null && (
            <p className="form-error">{messages.people.error(errorCode)}</p>
          )}
          <button className="primary-button" type="submit" disabled={busy || code.trim() === ""}>
            {busy && (
              <BusyIcon className="button-spinner" aria-hidden="true" size={17} />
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
        <CloseIcon aria-hidden="true" size={18} />
      </button>
    </div>
  );
}
