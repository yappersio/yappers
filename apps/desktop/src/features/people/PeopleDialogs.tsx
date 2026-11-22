import { FRIEND_REQUEST_NOTICE_MS, friendRequestNotice } from "./friendRequestSession";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { buildConversationRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import {
  commandErrorCode,
  requestFriend,
  type AppSnapshot,
  type FriendControlResponse,
} from "../../bridge/backend";
import { requestFriendByCode, resolveShortCode } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import type { MessageCatalog } from "../../i18n/types";
import { NetworkLoader } from "../../shared/network/NetworkLoader";
import { waitsForNetwork } from "../../shared/network/networkPhase";
import { useNetworkPhase } from "../../shared/network/useNetworkPhase";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { PermanentFriendCodeQr } from "./PermanentFriendCodeQr";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { keepShortCodeCaret } from "../shortCodes/keepShortCodeCaret";
import {
  formatShortCodeInput,
  isInlineCodeError,
  parseInviteInput,
} from "../shortCodes/shortCode";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import {
  friendCodeLookup,
  friendCodeToLookUp,
  friendRequestInviteText,
  previewStillShown,
  type FriendCodePreview,
} from "./friendCodePreview";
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
  const { messages } = useI18n();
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
      const settled = peopleSessionStore.getState().request;
      const notice = settled.phase === "settled" ? friendRequestNotice(settled.outcome) : null;
      if (notice !== null) {
        const copy = messages.people.requestNotice[notice];
        toast.show({ tone: "warning", title: copy.title, description: copy.detail, duration: FRIEND_REQUEST_NOTICE_MS,
          owner: "friend-request" });
      } else {
        toast.show({ tone: "positive", title: messages.people.requestSent, owner: "friend-request" });
      }
      // The dialog is locked while the request runs: it closes as completed, as the other locked
      // modals do; a user close is refused while locked and left it open (0.0.1 test #117).
      operation.complete();
      onClose();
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
      ownAccountId={accountId}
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
 * Contacts' Show QR code (design-system 10.11): the permanent friend code, one line, as a QR and a
 * code to copy (`PermanentFriendCodeQr`), with the long friend invite behind a collapsed Full link
 * when this device has one prepared.
 */
export function FriendCodeQrDialog({
  accountId,
  friendInvite,
  onClose,
  origin,
}: {
  accountId: string;
  friendInvite: string | null;
  onClose(): void;
  origin?: string;
}) {
  const { messages } = useI18n();
  return (
    <HubDialog
      open
      onClose={onClose}
      size="sm"
      title={messages.shortCodes.friendCodeQrTitle}
      closeLabel={messages.common.close}
      contentProps={{ "data-people-origin": origin }}
    >
      <PermanentFriendCodeQr accountId={accountId} fullInvite={friendInvite} />
    </HubDialog>
  );
}

/**
 * Add person (design-system 10.11, plan slice FF1, R-FRIEND-1): a
 * `HubFormDialog` md with one field for a friend code, a friend link or a
 * long friend invite. A code shows uppercased and grouped as it is typed
 * (`formatShortCodeInput`). A short code or a friend link is looked up first
 * (Find, `resolve_short_code`): the dialog shows who it stands for -- avatar,
 * signed name and account -- and Send request then goes out through
 * `request_friend_by_code`, naming that account (`friendCodePreview`); when
 * that account is already a friend, Send message opens their conversation
 * instead and no request goes out. Any edit of the field drops the preview. A long invite goes out at once
 * (`request_friend`). A code's own failures (malformed, not found, expired,
 * the registry unreachable, a Space code, one's own code, a code that now
 * leads elsewhere) sit in the field's message line, every other failure in
 * the dialog's feedback; Find shows busy, and Send request says "Sending" while the request
 * goes out, which may first solve the work its code asks (backlog item 7h). A code the dialog
 * opens with is looked up at once. The text stays
 * after a failure, so a typo can be fixed. While the network starts, the
 * feedback is the look's `NetworkLoader` and the action waits for it (C27);
 * a refusal that only said so is not shown as an error.
 */
export function AddFriendDialog({
  busy,
  errorCode,
  onClose,
  onSubmit,
  ownAccountId,
  initialCode = "",
  origin,
  scanTargetKey = "",
}: DialogStateProps & {
  onSubmit(request: (displayName: string) => Promise<FriendControlResponse>): Promise<void>;
  ownAccountId: string;
  initialCode?: string;
  origin?: string;
  scanTargetKey?: string;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const codes = messages.shortCodes;
  const [code, setCode] = useState(() => formatShortCodeInput(initialCode));
  const [preview, setPreview] = useState<FriendCodePreview | null>(null);
  const [lookingUp, setLookingUp] = useState(false);
  // A look-up answers only the text it was asked for; each edit starts a new one.
  const lookupGeneration = useRef(0);
  const [localError, setLocalError] = useState<string | null>(null);
  // A failure belongs to the text it was sent with; editing clears it.
  const [shownErrorCode, setShownErrorCode] = useState<string | null>(null);
  useEffect(() => {
    setShownErrorCode(errorCode);
    // A code that now leads elsewhere is looked up again before anything goes out.
    if (errorCode === "code_target_changed") setPreview(null);
  }, [errorCode]);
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

  function edited(value: string) {
    setCode(formatShortCodeInput(value));
    setPreview(null);
    lookupGeneration.current += 1;
    setLookingUp(false);
    setLocalError(null);
    setShownErrorCode(null);
  }

  async function lookUp(lookupCode: string) {
    lookupGeneration.current += 1;
    const generation = lookupGeneration.current;
    setLookingUp(true);
    try {
      const looked = friendCodeLookup(lookupCode, await resolveShortCode(lookupCode), ownAccountId);
      if (generation !== lookupGeneration.current) return;
      if (looked.kind === "preview") setPreview(looked.preview);
      else setShownErrorCode(looked.errorCode);
    } catch (error) {
      if (generation === lookupGeneration.current) setShownErrorCode(commandErrorCode(error));
    } finally {
      if (generation === lookupGeneration.current) setLookingUp(false);
    }
  }

  const input = parseInviteInput(code);
  const lookupCode = friendCodeToLookUp(input);
  const shown = previewStillShown(preview, input) ? preview : null;
  // A code that leads to someone already a friend opens their conversation instead of a request.
  const friend = useCanonicalStore((state) => shown !== null && state.loadState.kind === "ready"
    && state.loadState.snapshot.account.state === "ready"
    && state.loadState.snapshot.account.contacts.some((contact) =>
      contact.accountId === shown.accountId && contact.state === "accepted"));
  const navigate = useNavigate();
  // A code handed in with the dialog (a link, the empty friends list's field) is looked up at once.
  useEffect(() => {
    if (initialCode !== "" && lookupCode !== null && !connecting) void lookUp(lookupCode);
  }, []);

  async function submit(): Promise<FormSubmitResult> {
    if (input.kind === "empty") {
      setLocalError(codes.friendFieldRequired);
      return undefined;
    }
    if (input.kind === "malformed") {
      setLocalError(text.error("code_malformed"));
      return undefined;
    }
    if (input.kind === "long" && lookupCode === null) {
      const invite = friendRequestInviteText(input.text);
      await onSubmit((displayName) => requestFriend(invite, displayName));
      return undefined;
    }
    if (lookupCode === null) return undefined;
    if (shown === null) {
      await lookUp(lookupCode);
      return undefined;
    }
    if (friend) {
      void navigate(buildConversationRoute(shown.accountId), { state: productLocationState(ownAccountId) });
      onClose();
      return undefined;
    }
    await onSubmit((displayName) => requestFriendByCode(shown.code, displayName, shown.accountId));
    return undefined;
  }

  return (
    <HubFormDialog
      open
      onClose={onClose}
      title={text.addFriend}
      size="md"
      dirty={code.trim() !== ""}
      busy={busy || lookingUp}
      submitLabel={
        lookupCode !== null && shown === null
          ? codes.findPerson
          : friend
            ? codes.messageFriend
            : busy
            ? shown?.requestNeedsWork === true
              ? text.preparingRequest
              : text.sendingRequest
            : text.sendRequest
      }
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
        <HubTextField
          data-hub-initial-focus
          data-short-code-input=""
          value={code}
          onChange={(event) => {
            edited(event.target.value);
            // The reformatted text would put the caret at the end of the code.
            keepShortCodeCaret(event.target);
          }}
          autoComplete="off"
          autoCapitalize="characters"
          spellCheck={false}
          maxLength={2_749}
        />
      </HubField>
      {shown !== null && (
        <div data-scope="people-code-preview" data-part="root"
          className="hub-has-scope hub-scope-people-code-preview hub-has-part hub-part-root"
        >
          <HubAvatar seed={shown.accountId} name={shown.displayName ?? ""} size="2xl" standalone={false} />
          <div data-scope="people-code-preview" data-part="who"
            className="hub-has-scope hub-scope-people-code-preview hub-has-part hub-part-who"
          >
            <p data-scope="people-code-preview" data-part="name" dir="auto"
              data-user-text={shown.displayName === null ? undefined : ""}
              data-empty={shown.displayName === null ? "" : undefined}
              className="hub-has-scope hub-scope-people-code-preview hub-has-part hub-part-name"
            >
              {shown.displayName ?? codes.previewUnnamed}
            </p>
            <AccountIdentity accountId={shown.accountId} claimedName={shown.displayName} />
          </div>
          {!friend && (
            <p data-scope="people-code-preview" data-part="question" data-type="caption"
              className="hub-has-scope hub-scope-people-code-preview hub-has-part hub-part-question"
            >
              {codes.previewQuestion}
            </p>
          )}
        </div>
      )}
      <MobileQrScanButton kind="friend" targetKey={scanTargetKey} disabled={busy || lookingUp}
        onValue={edited} />
      <IOSQrScanButton kind="friend" targetKey={scanTargetKey} disabled={busy || lookingUp}
        onValue={edited} />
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
