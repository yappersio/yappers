import { useEffect, useState } from "react";

import { HubDisclosure } from "../primitive/HubDisclosure";

import { useI18n } from "../../../i18n/I18nProvider";
import {
  formatPairingCountdown,
  pairingExpiryAnnouncement,
  pairingSecondsLeft,
} from "../../../features/onboarding/pairing/model";
import { HubButton } from "../primitive/HubButton";
import { HubCopyField } from "../primitive/HubCopyField";
import { HubQrFrame } from "../primitive/HubQrFrame";
import "./pairingCodeDisplay.css";

/**
 * The live code, its countdown, copy field and expiry state, shared by both pairing sides.
 * UX-2: with a short code, the ten characters lead (typeable on a computer) and the long code
 * sits behind a disclosure as the paste fallback.
 */
export function PairingCodeDisplay({
  code,
  shortCode = null,
  expiresAtMs,
  step,
  newCode,
  onNewCode,
}: {
  code: string;
  shortCode?: string | null;
  expiresAtMs: number;
  step?: string;
  newCode: string;
  onNewCode(): void;
}) {
  const { messages } = useI18n();
  const copy = messages.devices;
  const [longOpen, setLongOpen] = useState(false);
  const secondsLeft = useSecondsLeft(expiresAtMs);
  const expired = secondsLeft === 0;
  const announcement = pairingExpiryAnnouncement(secondsLeft);
  if (expired) {
    return (
      <div data-scope="pairing" data-part="expired" role="status"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-expired"
      >
        <span data-type="panel-title">{copy.codeExpired}</span>
        <HubButton type="button" onClick={onNewCode}>{newCode}</HubButton>
      </div>
    );
  }
  return (
    <>
      {/* The QR, its countdown and the short code form one centred block; the long code
          below it keeps the dialog's full width. */}
      <div data-scope="pairing" data-part="offer"
        className="hub-has-scope hub-scope-pairing hub-has-part hub-part-offer"
      >
        <HubQrFrame value={code} label={messages.onboarding.pairingQrCode} size={224} />
        <p data-scope="pairing" data-part="countdown" data-type="meta" data-numeric=""
          className="hub-has-scope hub-scope-pairing hub-has-part hub-part-countdown"
        >
          {messages.onboarding.expiresIn(formatPairingCountdown(secondsLeft))}
        </p>
        {shortCode !== null && (
          <HubCopyField
            value={shortCode}
            noCut
            label={copy.shortCodeLabel}
            copyLabel={messages.onboarding.copyPairingCode}
            copiedLabel={messages.onboarding.pairingCodeCopied}
            failedLabel={messages.onboarding.pairingCodeCopyFailed}
          />
        )}
      </div>
      {shortCode !== null ? (
        <>
          <HubDisclosure open={longOpen} onOpenChange={setLongOpen} trigger={copy.longCodeToggle}>
            <HubCopyField
              value={code}
              label={copy.pairingCode}
              copyLabel={messages.onboarding.copyPairingCode}
              copiedLabel={messages.onboarding.pairingCodeCopied}
              failedLabel={messages.onboarding.pairingCodeCopyFailed}
            />
          </HubDisclosure>
        </>
      ) : (
        <HubCopyField
          value={code}
          label={copy.pairingCode}
          copyLabel={messages.onboarding.copyPairingCode}
          copiedLabel={messages.onboarding.pairingCodeCopied}
          failedLabel={messages.onboarding.pairingCodeCopyFailed}
        />
      )}
      {step !== undefined && <p data-type="caption">{step}</p>}
      <p
        data-scope="pairing"
        data-part="announce"
        className="hub-visually-hidden hub-has-scope hub-scope-pairing hub-has-part hub-part-announce"
        aria-live="polite"
      >
        {announcement === null ? "" : messages.onboarding.pairingExpiryAnnouncement(announcement)}
      </p>
    </>
  );
}

function useSecondsLeft(expiresAtMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtMs]);
  return pairingSecondsLeft(expiresAtMs, now);
}
