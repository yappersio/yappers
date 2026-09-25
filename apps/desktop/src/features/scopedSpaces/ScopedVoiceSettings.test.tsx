import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedVoiceDevicesResponse } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedVoiceSettingsControls } from "./ScopedVoiceSettings";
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
  selectedInputDeviceId: "mic-2",
  selectedOutputDeviceId: null,
};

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

describe("ScopedVoiceSettingsControls", () => {
  it("lists the input and output devices with the system default and the selection", () => {
    const html = render();
    expect(html).toContain("Input device");
    expect(html).toContain("Output device");
    expect(html).toContain(">Desk microphone (default)<");
    expect(html).toContain(">Unnamed device<");
    expect(html).toMatch(/<option value="mic-2" selected="">/);
    // The output follows the system default.
    expect(html).toMatch(/<option value="" selected="">System default<\/option>/);
  });

  it("offers voice activity by default and push to talk with its key once chosen", () => {
    const activity = render();
    expect(activity).toMatch(/<input(?=[^>]*value="voice_activity")(?=[^>]*checked="")[^>]*>/);
    expect(activity).not.toContain("Push-to-talk key");

    const ptt = render({ pushToTalk: true });
    expect(ptt).toMatch(/<input(?=[^>]*value="push_to_talk")(?=[^>]*checked="")[^>]*>/);
    expect(ptt).toContain('aria-label="Push-to-talk key: `. Change key"');
    expect(ptt).toContain("Also while Hub isn&#x27;t focused");
  });

  it("says when the global shortcut could not be registered and push to talk stays in the window", () => {
    const html = render({
      pushToTalk: true,
      shortcut: { ...DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE, global: true },
      globalShortcutStatus: "failed",
    });
    expect(html).toContain('role="alert"');
    expect(html).toContain("couldn&#x27;t be registered for every app");
    const turkish = render({
      pushToTalk: true,
      shortcut: { ...DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE, global: true },
      globalShortcutStatus: "failed",
      locale: "tr",
    });
    expect(turkish).toContain("tüm uygulamalar için kaydedilemedi");
  });

  it("waits while the devices load and shows the audio refusal's message", () => {
    expect(render({ devices: null, devicesStatus: "loading" })).toContain(
      "Loading audio devices…",
    );
    const refused = render({
      devices: null,
      devicesStatus: "error",
      devicesErrorCode: "scoped_audio_unavailable",
    });
    expect(refused).toContain("can&#x27;t be listed right now");
    expect(refused).toMatch(/<select disabled="">/);
  });
});
