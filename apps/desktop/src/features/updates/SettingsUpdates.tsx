import { useStore } from "zustand";
import { useEffect } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { SettingsGroup } from "../settings/SettingsPage";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { checkForUpdates, initializeUpdateVersion, openPlayStore, playManagesUpdates, updatesSupported, updateStore } from "./updateStore";
import { updateCopy } from "./updateCopy";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
export function SettingsUpdates() {
  const state = useStore(updateStore);
  const { locale } = useI18n();
  useEffect(() => { void initializeUpdateVersion().catch(() => undefined); }, []);
  if (!updatesSupported() && !playManagesUpdates()) return null;
  const text = updateCopy[locale];
  const busy = ["checking", "downloading", "cancelling", "installing"].includes(state.phase);
  return <SettingsGroup title={text.about}>
    <p data-type="body">{text.current}: <span data-update-current>{state.current || "—"}</span></p>
    {playManagesUpdates() ? <><p data-type="body">{text.managedByPlay}</p><HubButton variant="secondary" onClick={() => void openPlayStore()}>{text.openPlay}</HubButton></> : <>
    <HubButton variant="secondary" disabled={busy} onClick={() => void checkForUpdates(true)}>{state.phase === "checking" ? text.checking : text.check}</HubButton>
    {state.status === "latest" && <p role="status">{text.latest}</p>}
    {state.error && <p role="alert">{state.error === "installer" && isAndroidRuntime() ? text.androidInstallerError : text.errors[state.error]}</p>}
    {state.release && <div className="hub-update-notes"><h3 data-type="panel-title">{text.notes} · {state.release.version}</h3><p data-type="body">{state.release.notes || text.empty}</p></div>}
    </>}
  </SettingsGroup>;
}
