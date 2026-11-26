import { commandErrorMessage } from "../../i18n/commandErrors";
import { useState } from "react";
import type { ConnectionPrivacy } from "../../bridge/connectionPrivacyBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { toast } from "../../shared/ui/overlay/toast";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { ConnectionPrivacyCards } from "./ConnectionPrivacyCards";
import { loadConnectionPrivacy, saveConnectionPrivacy, useConnectionPrivacy } from "./connectionPrivacyStore";

export function ConnectionPrivacyStep({ onContinue, onBack }: { onContinue(): void; onBack(): void }) {
  const { messages, locale } = useI18n();
  const copy = messages.connectionPrivacy;
  const { settings, error } = useConnectionPrivacy();
  const [draft, setDraft] = useState<ConnectionPrivacy | null>(null);
  const [busy, setBusy] = useState(false);
  const value = draft ?? settings?.connectionPrivacy ?? "standard";
  async function continueStep() {
    if (busy) return;
    setBusy(true);
    try { await saveConnectionPrivacy(value); onContinue(); }
    catch (error) { toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "settings-save" }); }
    finally { setBusy(false); }
  }
  return <OnboardingCard step="connection-privacy" size="lg" wordmark title={copy.title}
    titleId="connection-privacy-title" feedbackLines={0} back={{ label: messages.common.back, onBack, disabled: busy }}
    actions={<HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} disabled={settings === null || busy} onClick={() => void continueStep()}>{messages.onboarding.continue}</HubButton>}>
    <ConnectionPrivacyCards value={value} onChange={setDraft} disabled={busy} labelledBy="connection-privacy-title" />
    <p className="connection-privacy-footer">{copy.footer}</p>
    {error !== null && (
      <HubCallout tone="warning" title={copy.loadFailed}
        actions={<HubButton variant="secondary" size="sm" onClick={() => void loadConnectionPrivacy()}>{messages.common.retry}</HubButton>} />
    )}
  </OnboardingCard>;
}
