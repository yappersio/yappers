// "Built-in screen capture" in Settings > Voice (Windows, decision 2026-11-21): on by default, the
// app captures and encodes the screen itself, which keeps windows and games smooth. Off, a share
// captures in the page, as before; for a machine where the built-in capture fails. Shown only
// where the host has the switch (`ScreenShareSettings.nativeCapture` is not `null`). A change
// holds the switch while it round-trips; a refusal keeps the old value and says so.

import { useEffect, useState } from "react";

import {
  getScreenShareSettings,
  setScreenShareNativeCapture,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

export function NativeCaptureSwitch() {
  const [value, setValue] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    getScreenShareSettings().then(
      (settings) => {
        if (live) setValue(settings.nativeCapture);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, []);
  if (value === null) return null;
  const change = async (enabled: boolean) => {
    setBusy(true);
    setFailed(false);
    try {
      const settings = await setScreenShareNativeCapture(enabled);
      setValue(settings.nativeCapture ?? enabled);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };
  return <NativeCaptureSwitchView value={value} busy={busy} failed={failed} onChange={change} />;
}

/** The switch itself, presentational. */
export function NativeCaptureSwitchView({
  value,
  busy,
  failed,
  onChange,
}: {
  value: boolean;
  busy: boolean;
  failed: boolean;
  onChange(enabled: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  return (
    <div data-scope="native-capture" data-part="root"
      className="hub-has-scope hub-scope-native-capture hub-has-part hub-part-root"
    >
      <HubSwitch
        checked={value}
        busy={busy}
        label={text.nativeCapture}
        description={text.nativeCaptureHint}
        onCheckedChange={onChange}
      />
      {failed && (
        <p data-scope="native-capture" data-part="failed" role="alert"
          className="hub-has-scope hub-scope-native-capture hub-has-part hub-part-failed"
        >
          {text.nativeCaptureFailed}
        </p>
      )}
    </div>
  );
}
