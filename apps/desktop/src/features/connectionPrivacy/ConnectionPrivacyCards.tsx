import { useI18n } from "../../i18n/I18nProvider";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import type { ConnectionPrivacy } from "../../bridge/connectionPrivacyBridge";
import "./connectionPrivacy.css";

/** The same native radio cards in onboarding and device Settings. */
export function ConnectionPrivacyCards({ value, onChange, disabled, labelledBy, compact = false }: {
  value: ConnectionPrivacy;
  onChange(value: ConnectionPrivacy): void;
  disabled?: boolean;
  labelledBy?: string;
  /** One line per card (Settings, where the rest sits in a (?)); onboarding shows every point. */
  compact?: boolean;
}) {
  const copy = useI18n().messages.connectionPrivacy;
  const points = (items: readonly string[]) => <span className="connection-privacy-points">
    {items.map(item => <span key={item}>{item}</span>)}
  </span>;
  return <HubChoiceCards className="connection-privacy-cards" legend={copy.title} labelledBy={labelledBy}
    value={value} disabled={disabled} debounceMs={0} onValueChange={next => onChange(next as ConnectionPrivacy)}
    options={[
      { value: "standard", label: <span className="connection-privacy-choice-title">{copy.standard}<small>{copy.recommended}</small></span>,
        description: points(compact ? [copy.standardIp] : [copy.standardSpeed, copy.standardDirect, copy.standardIp]) },
      { value: "private", label: copy.private,
        description: points(compact ? [copy.privateIp] : [copy.privateIp, copy.privateRelay, copy.privateLan, copy.privateSpeed, copy.privateFiles, copy.privateDefaults]) },
    ]} />;
}
