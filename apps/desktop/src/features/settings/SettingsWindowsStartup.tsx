import { useEffect, useRef, useState } from "react";
import { getStartWithWindows, setStartWithWindows } from "../../bridge/windowsStartupBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "./SettingsPage";

export function SettingsWindowsStartup() {
  const { messages, locale } = useI18n();
  const text = messages.settings;
  const [enabled, setEnabled] = useState(false);
  const [phase, setPhase] = useState<"loading" | "ready" | "error" | "unsupported">("loading");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const generation = useRef(0);
  const inFlight = useRef(false);

  useEffect(() => {
    const request = ++generation.current;
    setPhase("loading");
    setErrorCode(null);
    void getStartWithWindows().then(value => {
      if (request !== generation.current) return;
      if (value === null) setPhase("unsupported");
      else { setEnabled(value); setPhase("ready"); }
    }).catch((error: unknown) => { if (request === generation.current) { setPhase("error"); setErrorCode(commandErrorCode(error)); } });
    return () => { generation.current += 1; };
  }, [retry]);

  const change = async (value: boolean) => {
    if (inFlight.current || phase !== "ready") return;
    inFlight.current = true;
    const request = generation.current;
    setBusy(true); setFailed(false); setErrorCode(null);
    try {
      const confirmed = await setStartWithWindows(value);
      if (request === generation.current) setEnabled(confirmed);
    } catch (error) { if (request === generation.current) { setFailed(true); setErrorCode(commandErrorCode(error)); } }
    finally {
      inFlight.current = false;
      if (request === generation.current) setBusy(false);
    }
  };

  if (phase === "unsupported") return null;
  return <SettingsGroup title={text.windowsStartupTitle}>
    {phase === "loading" ? <p role="status">{messages.common.loading}</p> :
      phase === "error" ? <>
        <p role="alert">{commandErrorMessage(locale, errorCode)}</p>
        <HubButton onClick={() => setRetry(value => value + 1)}>{messages.common.retry}</HubButton>
      </> : <HubSwitch checked={enabled} onCheckedChange={value => { void change(value); }}
        busy={busy} label={text.startWithWindows} description={text.startWithWindowsDescription} />}
    {failed ? <p role="alert">{commandErrorMessage(locale, errorCode)}</p> : null}
  </SettingsGroup>;
}
