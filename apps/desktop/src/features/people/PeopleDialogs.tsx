import { useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  requestFriend,
  type AppSnapshot,
  type FriendControlResponse,
} from "../../bridge/backend";
import { requestFriendByCode } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import type { MessageCatalog } from "../../i18n/types";
import { NetworkLoader } from "../../shared/network/NetworkLoader";
import { waitsForNetwork } from "../../shared/network/networkPhase";
import { useNetworkPhase } from "../../shared/network/useNetworkPhase";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { keepShortCodeCaret } from "../shortCodes/keepShortCodeCaret";
import {
  formatShortCodeInput,
  isInlineCodeError,
  parseInviteInput,
} from "../shortCodes/shortCode";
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

  async function submit(request: (displayName: string) => Promise<FriendControlResponse>) {
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    const session = peopleSessionStore.getState();
    const generation = session.begin(accountId);
    activeGeneration.current = generation;
    try {
      const response = await request(requestDisplayName);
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
      scanTargetKey={`${accountId}:${sessionId}`}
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
      <div data-scope="people-qr" data-part="root"
        className="hub-has-scope hub-scope-people-qr hub-has-part hub-part-root"
      >
        <HubQrFrame value={friendInvite} label={text.friendInviteQr} size={320} />
        <HubCopyField
          value={friendInvite}
          label={text.friendInvite}
          copyLabel={messages.ui.copyField.copy}
          copiedLabel={messages.ui.copyField.copied}
          failedLabel={messages.ui.copyField.failed}
          format="middle"
        />
        <p data-scope="people-qr" data-part="detail" data-type="caption"
          className="hub-has-scope hub-scope-people-qr hub-has-part hub-part-detail"
        >
          {text.friendInviteQrDetail}
        </p>
      </div>
    </HubDialog>
  );
}

/**
 * Add person (design-system 10.11, plan slice FF1): a `HubFormDialog` md
 * with one field for a friend code or a long friend invite. A code shows
 * uppercased and grouped as it is typed (`formatShortCodeInput`) and goes
 * out through `request_friend_by_code`; anything else is a long invite
 * (`request_friend`). A code's own failures (malformed, not found, expired,
 * the registry unreachable, a Space code) sit in the field's message line,
 * every other failure in the dialog's feedback; Send request shows busy.
 * The text stays after a failure, so a typo can be fixed. While the network
 * starts, the feedback is the look's `NetworkLoader` and Send request waits
 * for it (C27); a refusal that only said so is not shown as an error.
 */
export function AddFriendDialog({
  busy,
  errorCode,
  onClose,
  onSubmit,
  initialCode = "",
  origin,
  scanTargetKey = "",
}: DialogStateProps & {
  onSubmit(request: (displayName: string) => Promise<FriendControlResponse>): Promise<void>;
  initialCode?: string;
  origin?: string;
  scanTargetKey?: string;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const codes = messages.shortCodes;
  const [code, setCode] = useState(() => formatShortCodeInput(initialCode, "friend"));
  const [localError, setLocalError] = useState<string | null>(null);
  // A failure belongs to the text it was sent with; editing clears it.
  const [shownErrorCode, setShownErrorCode] = useState<string | null>(null);
  useEffect(() => setShownErrorCode(errorCode), [errorCode]);
  const fieldError =
    localError ??
    (shownErrorCode !== null && isInlineCodeError(shownErrorCode)
      ? friendFieldError(shownErrorCode, text, codes)
      : null);
  const connecting = useNetworkPhase() === "connecting";
  const feedbackErrorCode =
    shownErrorCode !== null &&
    !isInlineCodeError(shownErrorCode) &&
    !(connecting && waitsForNetwork(shownErrorCode))
      ? shownErrorCode
      : null;

  async function submit(): Promise<FormSubmitResult> {
    const input = parseInviteInput(code);
    switch (input.kind) {
      case "empty":
        setLocalError(codes.friendFieldRequired);
        return undefined;
      case "malformed":
        setLocalError(text.error("code_malformed"));
        return undefined;
      case "code":
        await onSubmit((displayName) => requestFriendByCode(input.code, displayName));
        return undefined;
      case "long":
        await onSubmit((displayName) => requestFriend(input.text, displayName));
        return undefined;
    }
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
      submitDisabled={code.trim() === "" || connecting}
      feedback={
        connecting ? (
          <NetworkLoader label={codes.connecting} caption={codes.connecting} />
        ) : feedbackErrorCode !== null ? (
          <p data-scope="dialog" data-part="feedback-notice" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {text.error(feedbackErrorCode)}
          </p>
        ) : null
      }
      contentProps={{ "data-people-origin": origin }}
      onSubmit={submit}
    >
      <HubField label={codes.friendFieldLabel} description={codes.friendFieldHint} error={fieldError}>
        <input
          data-hub-initial-focus
          data-short-code-input=""
          value={code}
          onChange={(event) => {
            setCode(formatShortCodeInput(event.target.value, "friend"));
            setLocalError(null);
            setShownErrorCode(null);
            // The reformatted text would put the caret at the end of the code.
            keepShortCodeCaret(event.target);
          }}
          autoComplete="off"
          autoCapitalize="characters"
          spellCheck={false}
          maxLength={2_749}
        />
      </HubField>
      <MobileQrScanButton kind="friend" targetKey={scanTargetKey} disabled={busy} onValue={(value) => {
        setCode(formatShortCodeInput(value, "friend")); setLocalError(null); setShownErrorCode(null);
      }} />
      <IOSQrScanButton kind="friend" targetKey={scanTargetKey} disabled={busy} onValue={(value) => {
        setCode(formatShortCodeInput(value, "friend")); setLocalError(null); setShownErrorCode(null);
      }} />
    </HubFormDialog>
  );
}

/** A code failure in Add person's own words: a Space code names where it belongs. */
export function friendFieldError(
  errorCode: string,
  text: MessageCatalog["people"],
  codes: MessageCatalog["shortCodes"],
): string {
  return errorCode === "code_wrong_kind" ? codes.wrongKindInFriendField : text.error(errorCode);
}
