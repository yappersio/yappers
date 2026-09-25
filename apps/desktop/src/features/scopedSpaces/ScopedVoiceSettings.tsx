import { Keyboard } from "lucide-react";
import { useEffect, useId, useState, type KeyboardEvent } from "react";

import type {
  ScopedVoiceDevice,
  ScopedVoiceDevicesResponse,
} from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import {
  loadScopedVoiceDevices,
  selectScopedVoiceDevices,
  setScopedVoicePushToTalk,
  setScopedVoiceShortcut,
} from "./scopedVoiceActions";
import {
  scopedVoiceBindingFromEvent,
  scopedVoiceBindingLabel,
  type ScopedVoiceShortcutPreference,
} from "./scopedVoiceKeyBinding";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import {
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceDevicesStatus,
} from "./scopedVoiceStore";

/** The value the device selects use for "follow the system default"; a real device id is never empty. */
const SYSTEM_DEFAULT = "";

/**
 * The voice settings (plan slice V9), shared by the voice panel's device
 * popover and the settings page's voice section: the input and output
 * device, voice activity or push to talk, and push to talk's key and whether
 * it also works while another app is focused. Reads the voice store and
 * loads the device list when it mounts.
 */
export function ScopedVoiceSettings() {
  const devices = useScopedVoiceStore((state) => state.devices);
  const devicesStatus = useScopedVoiceStore((state) => state.devicesStatus);
  const devicesErrorCode = useScopedVoiceStore((state) => state.devicesErrorCode);
  const pushToTalk = useScopedVoiceStore((state) => state.voice?.pushToTalk ?? false);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const globalShortcutStatus = useScopedVoiceStore((state) => state.globalShortcutStatus);
  const pending = useScopedVoiceStore((state) => state.pending);
  const errorCode = useScopedVoiceStore((state) => state.errorCode);

  useEffect(() => {
    void loadScopedVoiceDevices(scopedVoiceStore);
  }, []);

  return (
    <ScopedVoiceSettingsControls
      devices={devices}
      devicesStatus={devicesStatus}
      devicesErrorCode={devicesErrorCode}
      pushToTalk={pushToTalk}
      shortcut={shortcut}
      globalShortcutStatus={globalShortcutStatus}
      busy={pending !== null}
      errorCode={errorCode}
      onSelectDevices={(input, output) =>
        void selectScopedVoiceDevices(scopedVoiceStore, input, output)
      }
      onPushToTalkChange={(enabled) => void setScopedVoicePushToTalk(scopedVoiceStore, enabled)}
      onShortcutChange={(next) => setScopedVoiceShortcut(scopedVoiceStore, next)}
    />
  );
}

/** The controls themselves, presentational so they render without the store. */
export function ScopedVoiceSettingsControls({
  devices,
  devicesStatus,
  devicesErrorCode,
  pushToTalk,
  shortcut,
  globalShortcutStatus,
  busy,
  errorCode,
  onSelectDevices,
  onPushToTalkChange,
  onShortcutChange,
}: {
  devices: ScopedVoiceDevicesResponse | null;
  devicesStatus: ScopedVoiceDevicesStatus;
  devicesErrorCode: string | null;
  pushToTalk: boolean;
  shortcut: ScopedVoiceShortcutPreference;
  globalShortcutStatus: ScopedVoiceGlobalShortcutStatus;
  /** A voice command is running; the controls wait for it. */
  busy: boolean;
  errorCode: string | null;
  onSelectDevices(inputDeviceId: string | null, outputDeviceId: string | null): void;
  onPushToTalkChange(enabled: boolean): void;
  onShortcutChange(shortcut: ScopedVoiceShortcutPreference): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const idPrefix = useId();
  const input = devices?.selectedInputDeviceId ?? null;
  const output = devices?.selectedOutputDeviceId ?? null;

  function deviceLabel(device: ScopedVoiceDevice): string {
    const name = device.name.trim().length > 0 ? device.name : text.unnamedDevice;
    return device.isDefault ? text.defaultDevice(name) : name;
  }

  function devicesSelect(
    label: string,
    list: readonly ScopedVoiceDevice[],
    selected: string | null,
    onChange: (deviceId: string | null) => void,
  ) {
    return (
      <label className="scoped-voice-setting">
        <span>{label}</span>
        <select
          value={selected ?? SYSTEM_DEFAULT}
          disabled={busy || devices === null}
          onChange={(event) =>
            onChange(event.target.value === SYSTEM_DEFAULT ? null : event.target.value)
          }
        >
          <option value={SYSTEM_DEFAULT}>{text.systemDefault}</option>
          {list.map((device) => (
            <option key={device.deviceId} value={device.deviceId}>
              {deviceLabel(device)}
            </option>
          ))}
        </select>
      </label>
    );
  }

  return (
    <div className="scoped-voice-settings">
      {devicesStatus === "loading" && devices === null && (
        <p className="scoped-voice-settings-note" role="status">
          {text.devicesLoading}
        </p>
      )}
      {devicesStatus === "error" && devicesErrorCode !== null && (
        <p className="scoped-voice-settings-error" role="alert">
          {messages.scopedSpaces.errorMessage(devicesErrorCode)}
        </p>
      )}
      {devicesSelect(text.inputDevice, devices?.inputs ?? [], input, (deviceId) =>
        onSelectDevices(deviceId, output),
      )}
      {devicesSelect(text.outputDevice, devices?.outputs ?? [], output, (deviceId) =>
        onSelectDevices(input, deviceId),
      )}
      <fieldset className="scoped-voice-input-mode" disabled={busy}>
        <legend>{text.inputMode}</legend>
        <label>
          <input
            type="radio"
            name={`${idPrefix}-mode`}
            value="voice_activity"
            checked={!pushToTalk}
            onChange={() => onPushToTalkChange(false)}
          />
          <span>{text.voiceActivity}</span>
        </label>
        <label>
          <input
            type="radio"
            name={`${idPrefix}-mode`}
            value="push_to_talk"
            checked={pushToTalk}
            onChange={() => onPushToTalkChange(true)}
          />
          <span>{text.pushToTalk}</span>
        </label>
      </fieldset>
      {pushToTalk && (
        <ScopedVoiceKeyControl
          shortcut={shortcut}
          globalShortcutStatus={globalShortcutStatus}
          onShortcutChange={onShortcutChange}
        />
      )}
      {errorCode !== null && (
        <p className="scoped-voice-settings-error" role="alert">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </div>
  );
}

/**
 * Push to talk's key: a button that, once pressed, takes the next key with
 * its modifiers as the new binding (Escape cancels, a modifier alone waits
 * for its key), and whether the key also works while another app is
 * focused, with the global shortcut's own standing when it failed or holds.
 */
function ScopedVoiceKeyControl({
  shortcut,
  globalShortcutStatus,
  onShortcutChange,
}: {
  shortcut: ScopedVoiceShortcutPreference;
  globalShortcutStatus: ScopedVoiceGlobalShortcutStatus;
  onShortcutChange(shortcut: ScopedVoiceShortcutPreference): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const hintId = useId();
  const [recording, setRecording] = useState(false);
  const keyLabel = scopedVoiceBindingLabel(shortcut.binding, text);

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (!recording) return;
    // The key being recorded reaches neither push to talk nor the popover.
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      setRecording(false);
      return;
    }
    const binding = scopedVoiceBindingFromEvent(event.nativeEvent);
    if (binding === null) return;
    setRecording(false);
    onShortcutChange({ ...shortcut, binding });
  }

  return (
    <div className="scoped-voice-key">
      <div className="scoped-voice-setting">
        <span>{text.pushToTalkKey}</span>
        <HubButton
          type="button"
          size="compact"
          className="scoped-voice-key-record"
          data-recording={recording ? "true" : "false"}
          aria-label={recording ? text.recordingKey : text.recordKeyLabel(keyLabel)}
          onClick={() => setRecording((current) => !current)}
          onBlur={() => setRecording(false)}
          onKeyDown={handleKeyDown}
        >
          <Keyboard aria-hidden="true" size={14} />
          {recording ? text.recordingKey : keyLabel}
        </HubButton>
      </div>
      <label className="scoped-voice-global">
        <input
          type="checkbox"
          checked={shortcut.global}
          aria-describedby={hintId}
          onChange={(event) => onShortcutChange({ ...shortcut, global: event.target.checked })}
        />
        <span>{text.globalShortcut}</span>
      </label>
      <p id={hintId} className="scoped-voice-settings-note">
        {text.globalShortcutHint}
      </p>
      {shortcut.global && globalShortcutStatus === "failed" && (
        <p className="scoped-voice-settings-error" role="alert">
          {text.globalShortcutFailed(keyLabel)}
        </p>
      )}
      {shortcut.global && globalShortcutStatus === "registered" && (
        <p className="scoped-voice-settings-note" role="status">
          {text.globalShortcutActive}
        </p>
      )}
    </div>
  );
}
