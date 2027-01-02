import { useStore } from "zustand";
import { useEffect } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { SettingsGroup, SettingsRow } from "../settings/SettingsPage";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ReleaseNotes } from "./ReleaseNotes";
import { checkForUpdates, initializeUpdateVersion, openPlayStore, playManagesUpdates, updatesSupported, updateStore } from "./updateStore";
export function SettingsUpdates() {
  const state = useStore(updateStore);
  const { messages, locale } = useI18n();
  useEffect(() => { void initializeUpdateVersion().catch(() => undefined); }, []);
  if (!updatesSupported() && !playManagesUpdates()) return null;
  const text = messages.updates;
  const busy = ["checking", "downloading", "cancelling", "installing"].includes(state.phase);
  const play = playManagesUpdates();
  // A settings row (F02): the version left, the action right of it.
  return <SettingsGroup title={text.about} description={play ? text.managedByPlay : undefined}>
    <SettingsRow label={text.current} description={<span data-update-current>{state.current || "–"}</span>}>
      {play
        ? <HubButton variant="secondary" size="sm" onClick={() => void openPlayStore()}>{text.openPlay}</HubButton>
        : <HubButton variant="secondary" size="sm" disabled={busy} onClick={() => void checkForUpdates(true)}>{state.phase === "checking" ? text.checking : text.check}</HubButton>}
    </SettingsRow>
    {!play && <>
    {state.status === "latest" && <p role="status">{text.latest}</p>}
    {state.error && <p role="alert">{commandErrorMessage(locale, state.error)}</p>}
    {state.release && <div className="hub-update-notes"><h3 data-type="panel-title">{text.notes} · {state.release.version}</h3>{state.release.notes.trim() ? <ReleaseNotes notes={state.release.notes} /> : <p data-type="body">{text.empty}</p>}</div>}
    </>}
  </SettingsGroup>;
}
