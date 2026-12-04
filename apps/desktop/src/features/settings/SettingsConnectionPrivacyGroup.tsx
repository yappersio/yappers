import { commandErrorMessage } from "../../i18n/commandErrors";
import { useEffect, useId, useRef, useState } from "react";
import type { ConnectionPrivacy } from "../../bridge/connectionPrivacyBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { ConnectionPrivacyCards } from "../connectionPrivacy/ConnectionPrivacyCards";
import { connectionPrivacyStore, loadConnectionPrivacy, saveConnectionPrivacy, useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { applyBehindRestartWarning, singleFlight, useNetworkRestartGuard } from "./networkRestart";
import { SettingsGroup, SettingsMoreInfo } from "./SettingsPage";

export function SettingsConnectionPrivacyGroup() {
  const { messages, locale } = useI18n();
  const copy = messages.connectionPrivacy;
  const labelId = useId();
  const { settings, error } = useConnectionPrivacy();
  const [busy, setBusy] = useState(false);
  const [once] = useState(singleFlight);
  const mounted = useRef(false);
  const guard = useNetworkRestartGuard();
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  async function change(choice: ConnectionPrivacy) {
    if (settings === null || choice === settings.connectionPrivacy) return;
    await once(async () => {
      setBusy(true);
      let applying = false;
      try {
        const result = await applyBehindRestartWarning(guard, settings.applies,
          () => mounted.current && (applying || connectionPrivacyStore.getState().settings === settings),
          async () => {
            applying = true;
            try { await saveConnectionPrivacy(choice); return { ok: true as const }; }
            catch (error) { return { ok: false as const, code: commandErrorCode(error) }; }
          });
        if (result.status === "done") toast.show({ owner: "settings-save",
          tone: result.value.ok ? "positive" : "danger",
          title: result.value.ok ? copy.saved : commandErrorMessage(locale, result.value.code) });
      } finally { if (mounted.current) setBusy(false); }
    });
  }
  return <SettingsGroup title={copy.device} info={<SettingsMoreInfo size="md"><ConnectionPrivacyDetails /></SettingsMoreInfo>}>
    <span id={labelId} className="hub-visually-hidden">{copy.device}</span>
    <ConnectionPrivacyCards compact labelledBy={labelId} value={settings?.connectionPrivacy ?? "standard"} onChange={choice => void change(choice)} disabled={busy || settings === null} />
    {error !== null && <HubButton onClick={() => void loadConnectionPrivacy()}>{messages.common.retry}</HubButton>}
  </SettingsGroup>;
}

/** What each choice means: the points the cards keep to one line in Settings. */
function ConnectionPrivacyDetails() {
  const { messages } = useI18n();
  const copy = messages.connectionPrivacy;
  return (
    <>
      <p>{messages.common.infoTips.privateMode.text}</p>
      <strong>{copy.standard}</strong>
      <ul>
        {[copy.standardSpeed, copy.standardDirect, copy.standardIp].map((item) => <li key={item}>{item}</li>)}
      </ul>
      <strong>{copy.private}</strong>
      <ul>
        {[copy.privateIp, copy.privateRelay, copy.privateLan, copy.privateSpeed, copy.privateFiles, copy.privateDefaults].map((item) => <li key={item}>{item}</li>)}
      </ul>
    </>
  );
}
