import { useStore } from "zustand";
import { useEffect } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { SettingsGroup, SettingsRow } from "../settings/SettingsPage";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { checkForUpdates, initializeUpdateVersion, openPlayStore, playManagesUpdates, updatesSupported, updateStore } from "./updateStore";
import { updateCopy } from "./updateCopy";
export function SettingsUpdates() {
  const state = useStore(updateStore);
  const { locale } = useI18n();
  useEffect(() => { void initializeUpdateVersion().catch(() => undefined); }, []);
  if (!updatesSupported() && !playManagesUpdates()) return null;
  const text = updateCopy[locale];
  const busy = ["checking", "downloading", "cancelling", "installing"].includes(state.phase);
  const play = playManagesUpdates();
  // A settings row (F02): the version left, the action right of it.
  return <SettingsGroup title={text.about} description={play ? text.managedByPlay : undefined}>
    <SettingsRow label={text.current} description={<span data-update-current>{state.current || "—"}</span>}>
      {play
        ? <HubButton variant="secondary" size="compact" onClick={() => void openPlayStore()}>{text.openPlay}</HubButton>
        : <HubButton variant="secondary" size="compact" disabled={busy} onClick={() => void checkForUpdates(true)}>{state.phase === "checking" ? text.checking : text.check}</HubButton>}
    </SettingsRow>
    {!play && <>
    {state.status === "latest" && <p role="status">{text.latest}</p>}
    {state.error && <p role="alert">{commandErrorMessage(locale, state.error)}</p>}
    {state.release && <div className="hub-update-notes"><h3 data-type="panel-title">{text.notes} · {state.release.version}</h3><p data-type="body">{state.release.notes || text.empty}</p></div>}
    </>}
  </SettingsGroup>;
}
