import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ScopedVoiceDevicesResponse } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked, textContent } from "../../test/markup";

import { ScopedVoiceSettingsControls, watchVoiceDevices } from "./ScopedVoiceSettings";
import {
  DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
  type ScopedVoiceShortcutPreference,
} from "./scopedVoiceKeyBinding";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import type { ScopedVoiceDevicesStatus } from "./scopedVoiceStore";

const DEVICES: ScopedVoiceDevicesResponse = {
  inputs: [
    { deviceId: "mic-1", name: "Desk microphone", isDefault: true },
    { deviceId: "mic-2", name: "", isDefault: false },
  ],
  outputs: [{ deviceId: "speakers", name: "Speakers", isDefault: true }],
  selectedInputDeviceId: "mic-1",
  selectedOutputDeviceId: null,
};

it("merges device changes and cancels a pending refresh on close", () => {
  vi.useFakeTimers();
  const devices = new EventTarget();
  const reload = vi.fn();
  const stop = watchVoiceDevices(devices, reload);
  try {
    devices.dispatchEvent(new Event("devicechange"));
    vi.advanceTimersByTime(200);
    devices.dispatchEvent(new Event("devicechange"));
    vi.advanceTimersByTime(299);
    expect(reload).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(reload).toHaveBeenCalledTimes(1);
    devices.dispatchEvent(new Event("devicechange"));
    stop();
    vi.advanceTimersByTime(300);
    expect(reload).toHaveBeenCalledTimes(1);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

function render({
  devices = DEVICES,
  devicesStatus = "ready",
  devicesErrorCode = null,
  pushToTalk = false,
  shortcut = DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
  globalShortcutStatus = "inactive",
  busy = false,
  locale = "en",
}: {
  devices?: ScopedVoiceDevicesResponse | null;
  devicesStatus?: ScopedVoiceDevicesStatus;
  devicesErrorCode?: string | null;
  pushToTalk?: boolean;
  shortcut?: ScopedVoiceShortcutPreference;
  globalShortcutStatus?: ScopedVoiceGlobalShortcutStatus;
  busy?: boolean;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceSettingsControls
        devices={devices}
        devicesStatus={devicesStatus}
        devicesErrorCode={devicesErrorCode}
        pushToTalk={pushToTalk}
        shortcut={shortcut}
        globalShortcutStatus={globalShortcutStatus}
        busy={busy}
        errorCode={null}
        onSelectDevices={() => {}}
        onPushToTalkChange={() => {}}
        onShortcutChange={() => {}}
      />
    </I18nProvider>,
  );
}

function comboboxText(html: string, name: string): string {
  const node = byRole(html, "combobox", name);
  if (node === null) throw new Error(`no select is named ${name}`);
  return textContent(node);
}

describe("ScopedVoiceSettingsControls", () => {
  it("shows the selected input device and the system default output in Yappers's own selects", () => {
    const html = render();
    expect(html).not.toContain("<select");
    expect(comboboxText(html, "Input device")).toContain("Desk microphone (default)");
    expect(comboboxText(html, "Output device")).toContain("System default");
  });

  it("keeps a device that disappeared shown as unavailable instead of switching silently", () => {
    const html = render({ devices: { ...DEVICES, selectedInputDeviceId: "unplugged" } });
    expect(comboboxText(html, "Input device")).toContain("Unavailable device");
  });

  it("offers voice activity by default, with the key row disabled rather than removed", () => {
    const activity = render();
    expect(isChecked(activity, "Voice activity")).toBe(true);
    expect(isChecked(activity, "Push to talk")).toBe(false);
    expect(hasPart(activity, "voice-settings", "key-row")).toBe(true);
    expect(activity).toContain("Choose Push to talk to use a key.");
    const switchNode = byRole(activity, "switch", "Works in other apps too");
    expect(switchNode).not.toBeNull();
    expect(switchNode !== null && "disabled" in switchNode.attrs).toBe(true);

    const ptt = render({ pushToTalk: true });
    expect(isChecked(ptt, "Push to talk")).toBe(true);
    expect(ptt).toContain("Press the button, then the key to hold while you talk.");
    const enabledSwitch = byRole(ptt, "switch", "Works in other apps too");
    expect(enabledSwitch !== null && "disabled" in enabledSwitch.attrs).toBe(false);
  });

  it("says in the switch's message line when the global shortcut failed or holds", () => {
    const failed = render({
      pushToTalk: true,
      shortcut: { ...DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE, global: true },
      globalShortcutStatus: "failed",
    });
    expect(failed).toContain("couldn&#x27;t be set for all apps");
    const active = render({
      pushToTalk: true,
      shortcut: { ...DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE, global: true },
      globalShortcutStatus: "registered",
    });
    expect(active).toContain("Works in every app while you&#x27;re in a voice channel.");
    const turkish = render({
      pushToTalk: true,
      shortcut: { ...DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE, global: true },
      globalShortcutStatus: "failed",
      locale: "tr",
    });
    expect(turkish).toContain("tüm uygulamalara atanamadı");
  });

  it("waits while the devices load and shows the audio refusal's message", () => {
    const refused = render({
      devices: null,
      devicesStatus: "error",
      devicesErrorCode: "scoped_audio_unavailable",
    });
    expect(byRole(refused, "alert")).toBeNull();
    expect(byRole(refused, "combobox", "Input device")?.attrs["aria-describedby"]).toBeTruthy();
    expect(refused).toContain("No microphone or speaker found");
  });
});
