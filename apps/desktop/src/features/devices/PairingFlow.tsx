import { flushSync } from "react-dom";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { Link2 } from "lucide-react";
import { useId, useRef, useState, type FormEvent } from "react";

import { approvePairing, commandErrorCode, type AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useAppearance } from "../../shared/theme/useAppearance";
import type { ExperienceId } from "../../shared/theme/experiences";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { MobileQrScanButton } from "../../mobile/MobileQrScanButton";
import { classifyScannedQr } from "../../mobile/qrScanModel";
import { IOSQrScanButton } from "../../shared/platform/IOSQrScanButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

export function PairDeviceModal({
  sessionId,
  accountId,
  onSnapshot,
  onClose,
  portal,
}: {
  sessionId: number;
  accountId: string;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const mobile = isMobileRuntime();
  const { effective } = useAppearance();
  const [payload, setPayload] = useState("");
  const [manual, setManual] = useState(!mobile);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [invalidCode, setInvalidCode] = useState(false);
  const [approved, setApproved] = useState(false);
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const formId = useId();

  function close() {
    if (busy) return;
    setPayload("");
    onClose();
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    void approve(payload);
  }

  /**
   * Approves `code` (test 0.0.1 #81): a malformed code says so at once; a well-formed one stays in
   * the locked field while "Connecting..." runs, so the press is answered before the network is.
   */
  async function approve(code: string) {
    const pairingCode = code.trim();
    if (pairingCode === "" || busy) return;
    if (classifyScannedQr(pairingCode, "pair") === null) {
      setErrorCode(null);
      setInvalidCode(true);
      return;
    }
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setBusy(true);
    setErrorCode(null);
    setInvalidCode(false);
    try {
      const response = await approvePairing(pairingCode);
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

  return (
    <HubDialog
      open
      portal={portal}
      onClose={close}
      size="md"
      dismissLocked={busy}
      busy={busy}
      closeLabel={messages.common.close}
      initialFocus={mobile ? "surface" : !approved ? fieldRef : "close"}
      contentProps={{ "data-pairing-sheet": mobile ? "" : undefined }}
      title={!approved ? messages.devices.pairNewDevice : messages.devices.pairingApproved}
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
        mobile && !approved && !manual && payload === "" ? undefined : !approved ? (
          <>
            {!mobile && <div data-scope="dialog" data-part="footer-secondary"
              className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
            >
              <HubButton type="button" variant="secondary" disabled={busy} onClick={close}>
                {messages.common.cancel}
              </HubButton>
            </div>}
            <HubButton
              type="submit"
              form={formId}
              variant="primary"
              busy={busy}
              disabled={payload.trim() === ""}
              icon={<Link2 aria-hidden="true" size={16} />}
            >
              {messages.devices.pair}
            </HubButton>
          </>
        ) : (
          <HubButton type="button" onClick={onClose}>
            {messages.common.close}
          </HubButton>
        )
      }
    >
      {!approved ? (
        <form id={formId} noValidate data-scope="dialog" data-part="form" onSubmit={(event) => void submit(event)}
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-form"
        >
          <MobileQrScanButton autoStart primary kind="pair" targetKey={`${accountId}:${sessionId}`} disabled={busy} onValue={(value) => { setPayload(value); setErrorCode(null); void approve(value); }} />
          <IOSQrScanButton autoStart primary kind="pair" targetKey={`${accountId}:${sessionId}`} disabled={busy} onValue={(value) => { setPayload(value); setErrorCode(null); void approve(value); }} />
          <p>{messages.devices.pairingAuthorityExplanation}</p>
          {mobile ? <HubDisclosure open={manual} onOpenChange={open => {
            flushSync(() => setManual(open)); if (open) fieldRef.current?.focus({ preventScroll: true });
          }} trigger={messages.devices.pairingEnterCode}>
            {codeField}
          </HubDisclosure> : codeField}
          {busy && (
            <p data-scope="pairing-approve" data-part="progress" data-type="body" role="status"
              className="hub-has-scope hub-scope-pairing-approve hub-has-part hub-part-progress"
            >
              <HubSpinner size={16} />
              {messages.devices.pairingConnecting}
            </p>
          )}
        </form>
      ) : (
        <div className="device-governance-result" role="status">
          <PairingMotif look={effective.experience} />
          <p>{messages.devices.pairingApprovedDetail}</p>
        </div>
      )}
    </HubDialog>
  );
}

/**
 * The pairing motif (design-system 4.x.1): two things joined by a path a
 * light travels, one per look. `offset-distance` is a compositor-friendly
 * transform (never `stroke-dashoffset`, per the pack performance checklist);
 * the path and timing are per-look in `styles/skins/devices-activity.css`,
 * which also freezes the dot under `:root[data-hub-motion="reduced"]`.
 */
function PairingMotif({ look }: { look: ExperienceId }) {
  return (
    <svg
      className="pairing-motif hub-has-scope hub-scope-pairing-motif hub-has-part hub-part-root"
      data-scope="pairing-motif"
      data-part="root"
      data-look={look}
      viewBox="0 0 240 120"
      role="presentation"
      aria-hidden="true"
    >
      {look === "sky" && (
        <>
          <circle data-part="node" cx="52" cy="60" r="28"
            className="hub-has-part hub-part-node"
          />
          <circle data-part="node" cx="188" cy="60" r="28"
            className="hub-has-part hub-part-node"
          />
          <path data-part="path" d="M 80 60 L 160 60"
            className="hub-has-part hub-part-path"
          />
          <circle data-part="dot" cx="0" cy="0" r="5"
            className="hub-has-part hub-part-dot"
          />
        </>
      )}
      {look === "night" && (
        <>
          <rect data-part="node" x="30" y="52" width="20" height="16" rx="2"
            className="hub-has-part hub-part-node"
          />
          <rect data-part="node" x="190" y="52" width="20" height="16" rx="2"
            className="hub-has-part hub-part-node"
          />
          <path data-part="path" d="M 50 60 L 190 60"
            className="hub-has-part hub-part-path"
          />
          <rect data-part="dot" x="-9" y="0" width="18" height="6" rx="3"
            className="hub-has-part hub-part-dot"
          />
        </>
      )}
      {look === "lens" && (
        <>
          <circle data-part="lens-blur" cx="60" cy="60" r="32"
            className="hub-has-part hub-part-lens-blur"
          />
          <circle data-part="lens-sharp" cx="60" cy="60" r="32"
            className="hub-has-part hub-part-lens-sharp"
          />
          <circle data-part="lens-blur" cx="180" cy="60" r="32"
            className="hub-has-part hub-part-lens-blur"
          />
          <circle data-part="lens-sharp" cx="180" cy="60" r="32"
            className="hub-has-part hub-part-lens-sharp"
          />
        </>
      )}
      {look === "horizon" && (
        <>
          <path data-part="path" d="M 24 84 Q 120 12 216 84"
            className="hub-has-part hub-part-path"
          />
          <circle data-part="node" cx="24" cy="84" r="5"
            className="hub-has-part hub-part-node"
          />
          <circle data-part="node" cx="216" cy="84" r="5"
            className="hub-has-part hub-part-node"
          />
          <circle data-part="dot" cx="0" cy="0" r="5"
            className="hub-has-part hub-part-dot"
          />
        </>
      )}
      {look === "pixel" && (
        <>
          <rect data-part="node" x="36" y="52" width="12" height="12"
            className="hub-has-part hub-part-node"
          />
          <rect data-part="node" x="192" y="52" width="12" height="12"
            className="hub-has-part hub-part-node"
          />
          <rect data-part="dot" x="0" y="0" width="8" height="8"
            className="hub-has-part hub-part-dot"
          />
        </>
      )}
      {look === "relay" && (
        <>
          <rect data-part="node" x="36" y="36" width="32" height="48"
            className="hub-has-part hub-part-node"
          />
          <rect data-part="node" x="172" y="36" width="32" height="48"
            className="hub-has-part hub-part-node"
          />
          <path data-part="path" d="M 68 60 L 172 60"
            className="hub-has-part hub-part-path"
          />
          <rect data-part="dot" x="-6" y="-6" width="12" height="12"
            className="hub-has-part hub-part-dot"
          />
          <rect data-part="hazard" x="20" y="96" width="200" height="6"
            className="hub-has-part hub-part-hazard"
          />
        </>
      )}
    </svg>
  );
}
