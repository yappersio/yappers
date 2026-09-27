import { useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  requestFriend,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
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
        peopleSessionStore.getState().abandon(accountId, activeGeneration.current);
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
      peopleSessionStore.getState().abandon(accountId, activeGeneration.current);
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

/**
 * Invite QR (design-system 10.11): `HubQrFrame` at 320 px, the invite text
 * below it in a `HubCopyField`.
 */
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
  const text = messages.people;
  return (
    <HubDialog
      open
      onClose={onClose}
      size="sm"
      title={text.friendInviteQr}
      closeLabel={messages.common.close}
      contentProps={{ "data-people-origin": origin }}
    >
      <div data-scope="people-qr" data-part="root">
        <HubQrFrame value={friendInvite} label={text.friendInviteQr} size={320} />
        <HubCopyField
          value={friendInvite}
          label={text.friendInvite}
          copyLabel={messages.ui.copyField.copy}
          copiedLabel={messages.ui.copyField.copied}
          failedLabel={messages.ui.copyField.failed}
          format="middle"
        />
        <p data-scope="people-qr" data-part="detail" data-type="caption">
          {text.friendInviteQrDetail}
        </p>
      </div>
    </HubDialog>
  );
}

/**
 * Add friend (design-system 10.11): a `HubFormDialog` md with the invite
 * field, an error in the message line, and Send request (busy).
 */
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
  const text = messages.people;
  const [code, setCode] = useState(initialCode);

  async function submit(): Promise<FormSubmitResult> {
    const submittedCode = code.trim();
    if (submittedCode === "") return undefined;
    setCode("");
    await onSubmit(submittedCode);
    return undefined;
  }

  return (
    <HubFormDialog
      open
      onClose={onClose}
      title={text.addFriend}
      size="md"
      dirty={code.trim() !== ""}
      busy={busy}
      submitLabel={text.sendRequest}
      submitDisabled={code.trim() === ""}
      feedback={errorCode !== null ? <p data-scope="dialog" data-part="feedback-notice" role="alert">{text.error(errorCode)}</p> : null}
      contentProps={{ "data-people-origin": origin }}
      onSubmit={submit}
    >
      <HubField label={text.friendInvite}>
        <input
          data-hub-initial-focus
          value={code}
          onChange={(event) => setCode(event.target.value)}
          autoComplete="off"
          spellCheck={false}
          maxLength={2_749}
        />
      </HubField>
    </HubFormDialog>
  );
}
