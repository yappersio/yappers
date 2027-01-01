import { anatomyProps } from "../../shared/ui/anatomy";
import { Settings2, SlidersHorizontal } from "lucide-react";
import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";

import type {
  ScopedVoiceDevice,
  ScopedVoiceDevicesResponse,
} from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubShortcutRecorder } from "../../shared/ui/primitive/HubShortcutRecorder";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import {
  scopedVoiceDeviceFeedbackElements,
  useScopedVoiceDeviceFeedback,
} from "./useScopedVoiceDeviceFeedback";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { CameraDeviceSelect } from "../calls/CameraDeviceSelect";
import { SoundboardVoiceSettings } from "../soundboard/SoundboardVoiceSettings";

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

const VOICE_ACTIVITY = "voice_activity";
const PUSH_TO_TALK = "push_to_talk";

/** Calls `reload` once a burst of device changes is over, until the returned stop. */
export function watchVoiceDevices(devices: EventTarget | undefined, reload: () => void) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  function changed() {
    clearTimeout(timer);
    timer = setTimeout(reload, 300);
  }
  devices?.addEventListener("devicechange", changed);
  return () => {
    devices?.removeEventListener("devicechange", changed);
    clearTimeout(timer);
  };
}

/**
 * The voice settings (design-system 10.3, 10.12.5), shared by the settings
 * popover of the voice panel and the stage bar and by the settings page's
 * voice section: the input and output device (a device that disappeared stays
 * shown as unavailable, never switched silently), the camera on a desktop, voice activity or push to
 * talk, push to talk's key in a row that is disabled rather than removed
 * under voice activity, and whether the key also works while another app is
 * focused, with the global shortcut's standing in the switch's message line,
 * and the soundboard's mute and volumes. Reads the voice store and loads the device list when it mounts.
 */
export function ScopedVoiceSettings() {
  const root = useRef<HTMLDivElement | null>(null);
  const accountId = useScopedVoiceStore((state) => state.accountId);
  const activation = useScopedVoiceStore((state) => state.activation);
  const devices = useScopedVoiceStore((state) => state.devices);
  const devicesStatus = useScopedVoiceStore((state) => state.devicesStatus);
  const devicesErrorCode = useScopedVoiceStore((state) => state.devicesErrorCode);
  const pushToTalk = useScopedVoiceStore((state) => state.voice?.pushToTalk ?? false);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const globalShortcutStatus = useScopedVoiceStore((state) => state.globalShortcutStatus);
  const pending = useScopedVoiceStore((state) => state.pending);
  const errorCode = useScopedVoiceStore((state) => state.errorCode);
  useScopedVoiceDeviceFeedback(accountId, activation, root);

  useEffect(() => {
    if (accountId === null) return;
    const reload = () => void loadScopedVoiceDevices(scopedVoiceStore);
    reload();
    let pending = false;
    const stop = watchVoiceDevices(navigator.mediaDevices, () => {
      pending = scopedVoiceStore.getState().devicesStatus === "loading";
      if (!pending) reload();
    });
    const unsubscribe = scopedVoiceStore.subscribe(state => {
      if (pending && state.devicesStatus !== "loading" && state.accountId === accountId) {
        pending = false;
        reload();
      }
    });
    return () => {
      stop();
      unsubscribe();
    };
  }, [accountId, activation]);

  return (
    <ScopedVoiceSettingsControls
      rootRef={root}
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
      camera={isMobileRuntime() ? undefined : <CameraDeviceSelect />}
      soundboard={<SoundboardVoiceSettings />}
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
  rootRef,
  camera,
  soundboard,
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
  rootRef?: RefObject<HTMLDivElement | null>;
  /** The camera picker, under the audio devices; a phone flips its cameras instead. */
  camera?: ReactNode;
  /** The soundboard's mute and volumes, last. */
  soundboard?: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const input = devices?.selectedInputDeviceId ?? null;
  const output = devices?.selectedOutputDeviceId ?? null;
  const loading = devicesStatus === "loading" && devices === null;
  const errorMessageId = useId();
  const devicesFailed = devicesStatus === "error" && devicesErrorCode !== null;
  const keyLabel = scopedVoiceBindingLabel(shortcut.binding, text);
  const mobile = isMobileRuntime();

  /** What "System default" opens: the device it resolves to, or no microphone at all. */
  function systemDefault(list: readonly ScopedVoiceDevice[], capture: boolean): string {
    if (devices === null) return text.systemDefault;
    const resolved = list.find((device) => device.isDefault);
    if (resolved === undefined) {
      return capture ? text.systemDefaultNoMicrophone : text.systemDefault;
    }
    return text.systemDefaultIs(
      resolved.name.trim().length > 0 ? resolved.name : text.unnamedDevice,
    );
  }

  function deviceOptions(list: readonly ScopedVoiceDevice[], capture: boolean): SelectOption[] {
    return [
      { value: SYSTEM_DEFAULT, label: loading ? text.devicesLoading :
        devicesStatus === "error" && devices === null ? text.devicesUnavailable
          : systemDefault(list, capture) },
      ...list.map((device) => {
        const name = device.name.trim().length > 0 ? device.name : text.unnamedDevice;
        return {
          value: device.deviceId,
          label: device.isDefault ? text.defaultDevice(name) : name,
        };
      }),
    ];
  }

  function deviceSelect(
    label: string,
    list: readonly ScopedVoiceDevice[],
    selected: string | null,
    capture: boolean,
    onChange: (deviceId: string | null) => void,
  ) {
    const stale =
      selected !== null &&
      devices !== null &&
      !list.some((device) => device.deviceId === selected);
    return (
      <HubSelect
        label={label}
        value={selected ?? SYSTEM_DEFAULT}
        options={deviceOptions(list, capture)}
        placeholder={text.systemDefault}
        size="sm"
        width="match"
        loading={loading}
        loadingLabel={text.devicesLoading}
        disabled={busy || devices === null}
        describedBy={devicesFailed ? errorMessageId : undefined}
        stale={
          stale
            ? { label: text.unavailableDevice, description: text.unavailableDeviceHint }
            : undefined
        }
        onValueChange={(value) => onChange(value === SYSTEM_DEFAULT ? null : value)}
      />
    );
  }

  const globalLine =
    shortcut.global && globalShortcutStatus === "failed"
      ? text.globalShortcutFailed(keyLabel)
      : shortcut.global && globalShortcutStatus === "registered"
        ? text.globalShortcutActive
        : text.globalShortcutHint;

  return (
    <div ref={rootRef} data-scope="voice-settings" data-part="root"
      aria-busy={loading || busy || undefined}
      className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-root"
    >
      {devicesFailed && (
        <HubVisuallyHidden id={errorMessageId}>
          {messages.scopedSpaces.errorMessage(devicesErrorCode!)}
        </HubVisuallyHidden>
      )}
      {deviceSelect(text.inputDevice, devices?.inputs ?? [], input, true, (deviceId) =>
        onSelectDevices(deviceId, output),
      )}
      {deviceSelect(text.outputDevice, devices?.outputs ?? [], output, false, (deviceId) =>
        onSelectDevices(input, deviceId),
      )}
      {camera}
      {/* A phone holds its on-screen button instead of a key (#30); the key row stays desktop's. */}
      <HubField label={text.inputMode} layout="row">
        <HubSegmented
          phone="select"
          label={text.inputMode}
          value={pushToTalk ? PUSH_TO_TALK : VOICE_ACTIVITY}
          disabled={busy}
          options={[
            { value: VOICE_ACTIVITY, label: text.voiceActivity },
            { value: PUSH_TO_TALK, label: text.pushToTalk },
          ]}
          onValueChange={(value) => onPushToTalkChange(value === PUSH_TO_TALK)}
        />
      </HubField>
      {!mobile ? <div
        data-scope="voice-settings"
        data-part="key-row"
        data-state={pushToTalk ? "enabled" : "disabled"} className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-key-row"
      >
        <HubField
          label={text.pushToTalkKey}
          description={pushToTalk ? text.pushToTalkKeyHint : text.pushToTalkOff}
          layout="row"
        >
          <HubShortcutRecorder
            value={keyLabel.split(" + ")}
            disabled={!pushToTalk}
            recordLabel={text.recordKey}
            listeningLabel={text.recordingKey}
            clearLabel={text.clearKey}
            onCapture={(event) => {
              const binding = scopedVoiceBindingFromEvent(event);
              if (binding === null) return false;
              onShortcutChange({ ...shortcut, binding });
              return true;
            }}
          />
        </HubField>
        <HubSwitch
          size="sm"
          checked={shortcut.global}
          disabled={!pushToTalk}
          label={text.globalShortcut}
          description={globalLine}
          onCheckedChange={(checked) => onShortcutChange({ ...shortcut, global: checked })}
        />
      </div> : null}
      {soundboard}
      {errorCode !== null && (
        <p data-scope="voice-settings" data-part="error" role="alert" className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-error">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </div>
  );
}

/**
 * The voice settings popover (the voice panel's and the stage bar's gear): a
 * button named "Voice settings" that opens `ScopedVoiceSettings`, forwarding
 * `tabIndex` so a toolbar can rove it. `part` names the trigger for the
 * skins (`data-voice-part`); `children` replaces the glyphs (by default the
 * sliders most concepts draw and the gear Open Sky draws, one shown per
 * dialect).
 */
export function ScopedVoiceSettingsPopover({
  part,
  tabIndex,
  children,
}: {
  part: string;
  tabIndex?: number;
  children?: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  return (
    <HubPopover
      ownedElements={scopedVoiceDeviceFeedbackElements}
      label={text.settings}
      title={text.settings}
      closeLabel={text.closeSettings}
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"tabIndex": tabIndex,
"className": "hub-icon-button",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "md",
"data-tone": "neutral",
"data-voice-part": part,
"aria-label": text.settings
})}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              {children ?? (
                <>
                  <span data-scope="voice-settings" data-part="icon-sliders" className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-icon-sliders">
                    <SlidersHorizontal size={18} />
                  </span>
                  <span data-scope="voice-settings" data-part="icon-gear" className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-icon-gear">
                    <Settings2 size={18} />
                  </span>
                </>
              )}
            </span>
          </button>
        ),
      }}
      renderContent={() => <ScopedVoiceSettings />}
    />
  );
}
