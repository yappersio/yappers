import { useEffect } from "react";
import { useStore } from "zustand";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
import { formatBytes } from "../../i18n/format";
import { ReleaseNotes } from "./ReleaseNotes";
import { cancelUpdate, checkForUpdates, dismissUpdate, downloadUpdate, openAndroidInstaller, restartUpdate, updatesSupported, updateStore } from "./updateStore";
import "./updates.css";

const CHECK_EVERY = 15 * 60 * 1000;
export function UpdateOwner({ ready }: { ready: boolean }) {
  const state = useStore(updateStore);
  const { messages, locale, localeTag } = useI18n();
  const text = messages.updates;
  const units = messages.common.units;
  useEffect(() => {
    if (!ready || !updatesSupported()) return;
    // The shell has committed before any network request begins. StrictMode cleans this timer.
    let last = 0;
    const check = () => { last = Date.now(); void checkForUpdates(); };
    const startup = setTimeout(check, 2000);
    const interval = setInterval(check, CHECK_EVERY);
    const resume = () => { if (document.visibilityState === "visible" && Date.now() - last >= CHECK_EVERY) check(); };
    document.addEventListener("visibilitychange", resume);
    return () => { clearTimeout(startup); clearInterval(interval); document.removeEventListener("visibilitychange", resume); };
  }, [ready]);
  if (!updatesSupported()) return null;
  const transferring = state.phase === "downloading" || state.phase === "cancelling";
  const locked = transferring || state.phase === "installing";
  const primary = state.phase === "handoff" ? text.install : state.phase === "restart" ? text.restart : isAndroidRuntime() ? text.androidDownload : text.download;
  const action = state.phase === "handoff" ? openAndroidInstaller : state.phase === "restart" ? restartUpdate : downloadUpdate;
  return <HubDialog open={state.open} onClose={dismissUpdate} title={state.release ? `${text.title} · ${state.release.version}` : text.about} description={text.safety} closeLabel={text.later} size="md" dismissLocked={locked} contentProps={{ "data-update-phase": state.phase }}
    footer={<>
      {transferring ? <HubButton variant="secondary" disabled={state.phase === "cancelling"} onClick={() => void cancelUpdate()}>{text.cancel}</HubButton> : <HubButton variant="secondary" disabled={locked} onClick={dismissUpdate}>{text.later}</HubButton>}
      <HubButton variant="primary" disabled={locked || state.phase === "checking"} onClick={() => void (state.release ? action() : checkForUpdates(true))}>{state.phase === "installing" ? text.installing : state.release ? primary : text.retry}</HubButton>
    </>}
    feedback={state.error ? <p role="alert" data-update-error={state.error}>{commandErrorMessage(locale, state.error)}</p> : state.status === "cancelled" ? <p role="status">{text.cancelled}</p> : null}>
    {state.release && <div className="hub-update-notes"><h3 data-type="panel-title">{text.notes}</h3>{state.release.notes.trim() ? <ReleaseNotes notes={state.release.notes} /> : <p data-type="body">{text.empty}</p>}</div>}
    {transferring && <div className="hub-update-progress" aria-live="polite"><p>{text.downloading} {formatBytes(state.downloaded, localeTag, units)}{state.total ? ` / ${formatBytes(state.total, localeTag, units)}` : ""}</p><HubProgress label={text.downloading} value={state.total ? state.downloaded / state.total : undefined} /></div>}
    {state.phase === "handoff" && <p role="status">{text.handoff}</p>}
  </HubDialog>;
}
