import { flushSync } from "react-dom";
import { Link2 } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";

import {
  answerPairingWords,
  approvePairing,
  cancelPairingCode,
  commandErrorCode,
  showPairingCode,
  type AppSnapshot,
  type PairingApprovalSnapshot,
  type PairingInvitationSnapshot,
} from "../../bridge/backend";
import { ComparisonWords } from "../../shared/ui/pairing/ComparisonWords";
import { PairingCodeDisplay } from "../../shared/ui/pairing/PairingCodeDisplay";
import { canScanQr } from "../../shared/platform/canScanQr";
import { useRootPassword } from "../lock/useRootPassword";
import { useI18n } from "../../i18n/I18nProvider";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { classifyScannedQr } from "../../mobile/qrScanModel";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/**
 * Pairing's progress and result, on the shared status layout (#184): the look's large
 * animation, one step line under it, and the actions at the bottom. The code form stays a form
 * dialog; this replaces it only while the approval runs and once the device is approved, so the
 * fixed stage crossfades from "Connecting…" to the result without the dialog resizing. The one
 * extra detail (what approving grants) sits behind the header's (?).
 */
export function PairDeviceStatus({
  approved,
  busy,
  mobile,
  onClose,
  portal,
  comparison,
  accountId,
  accountDisplayName,
  onAnswerWords,
  error = null,
  reverse = false,
}: {
  approved: boolean;
  busy: boolean;
  mobile: boolean;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
  error?: string | null;
  /** D2: a code this device showed; the person picks the words instead of reading them here. */
  reverse?: boolean;
  comparison?: PairingApprovalSnapshot | null;
  accountId?: string;
  accountDisplayName?: string | null;
  onAnswerWords?(sessionId: string, matches: boolean): void;
}) {
  const { messages } = useI18n();
  const words = comparison ?? null;
  return (
    <HubStatusDialog
      open
      portal={portal}
      onClose={onClose}
      size="md"
      title={approved
        ? messages.devices.pairingApproved
        : error !== null
          ? messages.devices.pairNewDevice
          : words !== null
            ? messages.devices.comparisonTitle
            : messages.devices.pairNewDevice}
      closeLabel={messages.common.close}
      step={approved || error !== null || words !== null
        ? ""
        : reverse
          ? messages.devices.reachingNewDevice
          : messages.devices.pairingConnecting}
      result={approved ? messages.devices.pairingApprovedDetail : error}
      stageContent={words !== null && accountId !== undefined ? (
        reverse ? (
          <ApproverWordPick
            sessionId={words.sessionId}
            words={words.words}
            decoys={words.decoys}
            confirmed={words.confirmed}
            step={words.confirmed
              ? messages.devices.comparisonApproverConfirmed
              : messages.devices.comparisonApproverStepReverse}
            primary={messages.devices.comparisonMatch}
            secondary={messages.devices.comparisonMismatch}
            onAnswer={(matches) => onAnswerWords?.(words.sessionId, matches)}
          />
        ) : (
          <ComparisonWords
            words={words.words}
            accountLabel={messages.devices.comparisonApproverAccount}
            accountId={accountId}
            displayName={accountDisplayName ?? null}
            noName={messages.devices.comparisonNoName}
            step={words.confirmed
              ? messages.devices.comparisonApproverConfirmed
              : messages.devices.comparisonApproverStep}
            confirmed={words.confirmed}
            primary={messages.devices.comparisonMatch}
            secondary={messages.devices.comparisonMismatch}
            onAnswer={(matches) => onAnswerWords?.(words.sessionId, matches)}
          />
        )
      ) : undefined}
      tip={approved ? undefined : words !== null ? {
        label: messages.devices.comparisonWhy,
        children: (
          <p>{reverse
            ? messages.devices.comparisonWhyBodyReverse
            : messages.devices.comparisonWhyBody}</p>
        ),
      } : {
        label: messages.common.details,
        children: messages.devices.pairingAuthorityExplanation,
      }}
      dismissLocked={busy}
      busy={busy}
      footer={words !== null
        ? undefined
        : reverse && !approved && error === null
          ? <HubButton type="button" variant="secondary" onClick={onClose}>{messages.common.cancel}</HubButton>
          : approved || error !== null
            ? <HubButton type="button" onClick={onClose}>{messages.common.close}</HubButton>
            : <>
              {!mobile && (
                <div data-scope="dialog" data-part="footer-secondary"
                  className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
                >
                  <HubButton type="button" variant="secondary" disabled>{messages.common.cancel}</HubButton>
                </div>
              )}
              <HubButton type="button" variant="primary" busy icon={<Link2 aria-hidden="true" size={16} />}>
                {messages.devices.pair}
              </HubButton>
            </>}
    />
  );
}

/** D2: the approver picks the four words shown on the new device from a short list. */
function ApproverWordPick({
  sessionId,
  words,
  decoys,
  confirmed,
  step,
  primary,
  secondary,
  onAnswer,
}: {
  sessionId: string;
  words: [string, string, string, string];
  decoys: [string, string, string] | null;
  confirmed: boolean;
  step: string;
  primary: string;
  secondary: string;
  onAnswer(matches: boolean): void;
}) {
  const wordKey = words.join("\u0000");
  const decoyKey = (decoys ?? []).join("\u0000");
  const candidates = useMemo(() => {
    // The host draws the three decoys from the same 2048-word list; the order is fresh for
    // this session, from the OS randomness source (never a hash of the session id).
    const all = [...words, ...(decoys ?? [])];
    const random = new Uint32Array(1);
    for (let index = all.length - 1; index > 0; index -= 1) {
      crypto.getRandomValues(random);
      const swap = random[0] % (index + 1);
      [all[index], all[swap]] = [all[swap], all[index]];
    }
    return all;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId, wordKey, decoyKey]);
  const [selected, setSelected] = useState<string[]>([]);
  if (confirmed) {
    return <p data-type="caption">{step}</p>;
  }
  return (
    <div data-scope="pairing" data-part="word-pick"
      className="hub-has-scope hub-scope-pairing hub-has-part hub-part-word-pick"
    >
      <p data-type="body">{step}</p>
      <ul>
        {candidates.map((word) => {
          const chosen = selected.includes(word);
          return (
            <li key={word}>
              <HubButton
                type="button"
                size="compact"
                variant={chosen ? "primary" : "secondary"}
                data-selected={chosen ? "" : undefined}
                onClick={() => setSelected((current) => current.includes(word)
                  ? current.filter((item) => item !== word)
                  : current.length < 4 ? [...current, word] : current)}
              >
                {word}
              </HubButton>
            </li>
          );
        })}
      </ul>
      <HubButton
        type="button"
        variant="primary"
        disabled={[...selected].sort().join("\u0000") !== [...words].sort().join("\u0000")}
        onClick={() => onAnswer(true)}
      >
        {primary}
      </HubButton>
      <HubButton type="button" variant="secondary" onClick={() => onAnswer(false)}>
        {secondary}
      </HubButton>
    </div>
  );
}

export function PairDeviceModal({
  sessionId,
  accountId,
  accountDisplayName,
  pairingApproval,
  pairingInvitation,
  onSnapshot,
  onClose,
  portal,
}: {
  sessionId: number;
  accountId: string;
  accountDisplayName: string | null;
  pairingApproval: PairingApprovalSnapshot | null;
  pairingInvitation: PairingInvitationSnapshot | null;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const mobile = isMobileRuntime();
  const [payload, setPayload] = useState("");
  const [manual, setManual] = useState(!mobile);
  const [busy, setBusy] = useState(false);
  const [scanStarted, setScanStarted] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [invalidCode, setInvalidCode] = useState(false);
  const [approved, setApproved] = useState(false);
  const [showingCode, setShowingCode] = useState(false);
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const formId = useId();
  const password = useRootPassword(accountId);
  const invitationActive = pairingInvitation !== null || showingCode;

  async function showCode() {
    if (busy) return;
    const secret = await password.request();
    if (secret === null) return;
    setBusy(true);
    setErrorCode(null);
    setShowingCode(true);
    try {
      const snapshot = await showPairingCode(secret === "" ? undefined : secret);
      onSnapshot(snapshot);
    } catch (error) {
      setShowingCode(false);
      setErrorCode(commandErrorCode(error));
    } finally {
      setBusy(false);
    }
  }

  async function cancelCode() {
    if (pairingInvitation !== null) {
      try {
        const snapshot = await cancelPairingCode(pairingInvitation.sessionId);
        onSnapshot(snapshot);
      } catch (error) {
        setErrorCode(commandErrorCode(error));
      }
    }
    setShowingCode(false);
  }

  useEffect(() => {
    if (!canScanQr() && pairingInvitation === null && !showingCode) void showCode();
    // The default is evaluated once at open; a later snapshot is the code itself.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function close() {
    if (busy) return;
    if (invitationActive) void cancelCode();
    setPayload("");
    onClose();
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    void approve(payload);
  }

  /**
   * Approves `code` (test 0.0.1 #81): a malformed code says so at once; a well-formed one shows
   * the shared status stage while "Connecting..." runs, so the press is answered before the
   * network is.
   */
  async function approve(code: string) {
    const pairingCode = code.trim();
    if (pairingCode === "" || busy) return;
    if (classifyScannedQr(pairingCode, "pair") === null) {
      setErrorCode(null);
      setInvalidCode(true);
      return;
    }
    const secret = await password.request();
    if (secret === null) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    // The scanner answers once; a failed approval returns to the form with its error and must
    // not reopen the camera over it. A manual "Scan QR" press still works.
    setScanStarted(true);
    setBusy(true);
    setErrorCode(null);
    setInvalidCode(false);
    try {
      const response = await approvePairing(
        pairingCode,
        secret === "" ? undefined : secret,
      );
      if (
        response.snapshot.account.state !== "ready" ||
        response.snapshot.account.accountId !== accountId
      ) {
        setErrorCode("pairing_response_target_mismatch");
        operation.invalidate();
        return;
      }
      onSnapshot(response.snapshot);
      setPayload("");
      setApproved(true);
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      operation.release();
      setBusy(false);
    }
  }

  const codeField = (
    <HubField label={messages.devices.pairingCode}>
      <HubTextArea
        ref={fieldRef}
        value={payload}
        readOnly={busy}
        aria-invalid={invalidCode || errorCode !== null || undefined}
        onChange={(event) => {
          const next = event.target.value;
          setPayload(next);
          setInvalidCode(false);
          setErrorCode(null);
          // A whole code pasted or typed in goes at once: no extra press, no silent wait.
          if (classifyScannedQr(next, "pair") !== null) void approve(next);
        }}
        maxLength={2_048}
        rowsMin={mobile ? 2 : 3}
        rowsMax={mobile ? 4 : 8}
        autoCapitalize="none"
      />
    </HubField>
  );

  // The approval running, or its result: one shared status surface, never an inline spinner or a
  // second result block under the form.
  function answerWords(wordsSession: string, matches: boolean) {
    void answerPairingWords(wordsSession, matches)
      .then(onSnapshot)
      .catch((error: unknown) => setErrorCode(commandErrorCode(error)));
  }

  if (pairingInvitation?.state === "shown" && pairingInvitation.pairingCode !== null) {
    return (
      <HubDialog
        open
        portal={portal}
        onClose={() => void cancelCode()}
        size="md"
        closeLabel={messages.common.close}
        title={messages.devices.pairNewDevice}
        feedback={<p>{messages.devices.showCodeStep}</p>}
        footer={<>
          <HubButton type="button" variant="secondary" onClick={() => void cancelCode()}>
            {messages.common.cancel}
          </HubButton>
          <HubButton type="button" onClick={() => { setManual(true); void cancelCode(); }}>
            {messages.devices.enterCodeInstead}
          </HubButton>
        </>}
      >
        <p data-type="caption">{messages.devices.keepCodePrivateBody}</p>
        <PairingCodeDisplay
          code={pairingInvitation.pairingCode}
          expiresAtMs={pairingInvitation.expiresAtMs}
          newCode={messages.devices.newCode}
          onNewCode={() => void showCode()}
        />
      </HubDialog>
    );
  }

  if (pairingInvitation !== null || showingCode) {
    return <PairDeviceStatus
      approved={pairingInvitation?.state === "approved"}
      busy={pairingInvitation?.state === "connecting"}
      reverse={pairingInvitation !== null}
      mobile={mobile}
      onClose={pairingInvitation?.state === "approved" ? onClose : close}
      portal={portal}
      error={pairingInvitation?.state === "failed"
        ? messages.devices.error(pairingInvitation.errorCode ?? "pairing_approval_failed")
        : null}
      comparison={pairingApproval}
      accountId={accountId}
      accountDisplayName={accountDisplayName}
      onAnswerWords={answerWords} />;
  }

  if (busy || approved) {
    return <PairDeviceStatus approved={approved} busy={busy} mobile={mobile}
      onClose={approved ? onClose : close} portal={portal}
      comparison={pairingApproval}
      accountId={accountId}
      accountDisplayName={accountDisplayName}
      onAnswerWords={answerWords} />;
  }

  return (
    <>
    <HubDialog
      open
      portal={portal}
      onClose={close}
      size="md"
      closeLabel={messages.common.close}
      initialFocus={mobile ? "surface" : fieldRef}
      contentProps={{ "data-pairing-sheet": mobile ? "" : undefined }}
      title={messages.devices.pairNewDevice}
      feedback={
        errorCode === null && !invalidCode ? undefined : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" data-selectable="" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {errorCode === null ? messages.devices.pairingCodeInvalid : messages.devices.error(errorCode)}
          </p>
        )
      }
      footer={
        mobile && !manual && payload === "" ? undefined : (
          <>
            {!mobile && <div data-scope="dialog" data-part="footer-secondary"
              className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
            >
              <HubButton type="button" variant="secondary" onClick={close}>
                {messages.common.cancel}
              </HubButton>
            </div>}
            <HubButton
              type="submit"
              form={formId}
              variant="primary"
              disabled={payload.trim() === ""}
              icon={<Link2 aria-hidden="true" size={16} />}
            >
              {messages.devices.pair}
            </HubButton>
          </>
        )
      }
    >
      <form id={formId} noValidate data-scope="dialog" data-part="form" onSubmit={(event) => void submit(event)}
        className="hub-has-scope hub-scope-dialog hub-has-part hub-part-form"
      >
        <MobileQrScanButton autoStart={!scanStarted} primary kind="pair" targetKey={`${accountId}:${sessionId}`} onValue={(value) => { setPayload(value); setErrorCode(null); void approve(value); }} />
        <IOSQrScanButton autoStart={!scanStarted} primary kind="pair" targetKey={`${accountId}:${sessionId}`} onValue={(value) => { setPayload(value); setErrorCode(null); void approve(value); }} />
        <HubButton type="button" onClick={() => { setManual(true); void showCode(); }}>
          {messages.devices.showCodeInstead}
        </HubButton>
        <p>{messages.devices.pairingAuthorityExplanation}</p>
        {mobile ? <HubDisclosure open={manual} onOpenChange={open => {
          flushSync(() => setManual(open)); if (open) fieldRef.current?.focus({ preventScroll: true });
        }} trigger={messages.devices.enterCodeInstead}>
          {codeField}
        </HubDisclosure> : codeField}
      </form>
    </HubDialog>
    {password.prompt}
    </>
  );
}
