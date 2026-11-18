import { useEffect, useRef, useState } from "react";
import { getStartWithWindows, setStartWithWindows } from "../../bridge/windowsStartupBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "./SettingsPage";

export function SettingsWindowsStartup() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [enabled, setEnabled] = useState(false);
  const [phase, setPhase] = useState<"loading" | "ready" | "error" | "unsupported">("loading");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const generation = useRef(0);
  const inFlight = useRef(false);

  useEffect(() => {
    const request = ++generation.current;
    setPhase("loading");
    void getStartWithWindows().then(value => {
      if (request !== generation.current) return;
      if (value === null) setPhase("unsupported");
      else { setEnabled(value); setPhase("ready"); }
    }).catch(() => { if (request === generation.current) setPhase("error"); });
    return () => { generation.current += 1; };
  }, [retry]);

  const change = async (value: boolean) => {
    if (inFlight.current || phase !== "ready") return;
    inFlight.current = true;
    const request = generation.current;
    setBusy(true); setFailed(false);
    try {
      const confirmed = await setStartWithWindows(value);
      if (request === generation.current) setEnabled(confirmed);
    } catch { if (request === generation.current) setFailed(true); }
    finally {
      inFlight.current = false;
      if (request === generation.current) setBusy(false);
    }
  };

  if (phase === "unsupported") return null;
  return <SettingsGroup title={text.windowsStartupTitle}>
    {phase === "loading" ? <HubLoading size="inline" label={messages.common.loading} /> :
      phase === "error" ? <>
        <p role="alert">{text.windowsStartupFailed}</p>
        <HubButton onClick={() => setRetry(value => value + 1)}>{messages.common.retry}</HubButton>
      </> : <HubSwitch checked={enabled} onCheckedChange={value => { void change(value); }}
        busy={busy} label={text.startWithWindows} />}
    {failed ? <p role="alert">{text.windowsStartupFailed}</p> : null}
  </SettingsGroup>;
}
