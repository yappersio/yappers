import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedVoicePanel, ScopedVoicePanelContainer } from "./ScopedVoicePanel";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import type { ScopedVoiceCommand } from "./scopedVoiceStore";

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);

function voice(overrides: Partial<ScopedVoiceState> = {}): ScopedVoiceState {
  return {
    channel: { spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: false, deafened: false },
    mediaActive: true,
    mediaError: null,
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    ...overrides,
  };
}

function render({
  state = voice(),
  pending = null,
  errorCode = null,
  globalShortcutStatus = "inactive",
  locale = "en",
}: {
  state?: ScopedVoiceState;
  pending?: ScopedVoiceCommand | null;
  errorCode?: string | null;
  globalShortcutStatus?: ScopedVoiceGlobalShortcutStatus;
  locale?: "en" | "tr";
} = {}) {
  const channel = state.channel;
  if (channel === null) throw new Error("the panel shows only in a voice channel");
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoicePanel
        voice={state}
        channel={channel}
        channelName="lounge"
        spaceName="Friends"
        pending={pending}
        errorCode={errorCode}
        pushToTalkKey="`"
        globalShortcutStatus={globalShortcutStatus}
        settings={<p>settings</p>}
        onToggleMute={() => {}}
        onToggleDeafen={() => {}}
        onLeave={() => {}}
        onRetryMedia={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of the one button whose accessible name is `label`. */
function button(html: string, label: string): string {
  const match = html.match(new RegExp(`<button[^>]*aria-label="${label}"[^>]*>`));
  if (match === null) throw new Error(`no button is named ${label}`);
  return match[0];
}

describe("ScopedVoicePanelContainer", () => {
  it("shows no panel while this device is in no voice channel", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedVoicePanelContainer accountId="acc-1" spaces={[]} />
      </I18nProvider>,
    );
    expect(html).toBe("");
  });
});

describe("ScopedVoicePanel", () => {
  it("says voice is connected, where, and offers mute, deafen, settings and disconnect", () => {
    const html = render();
    expect(html).toContain('aria-label="Voice"');
    expect(html).toContain("Voice connected");
    expect(html).toContain("lounge / Friends");
    expect(button(html, "Mute")).toContain('aria-pressed="false"');
    expect(button(html, "Deafen")).toContain('aria-pressed="false"');
    expect(button(html, "Voice settings")).toContain('aria-haspopup="dialog"');
    expect(button(html, "Voice settings")).toContain('aria-expanded="false"');
    expect(button(html, "Disconnect")).not.toContain("disabled");
    expect(html).not.toContain('role="alert"');
  });

  it("marks mute and deafen pressed while they are on", () => {
    const html = render({
      state: voice({
        channel: { spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: true, deafened: true },
      }),
    });
    expect(button(html, "Mute")).toContain('aria-pressed="true"');
    expect(button(html, "Deafen")).toContain('aria-pressed="true"');
  });

  it("waits while a command runs, and says it is connecting during a join", () => {
    const html = render({ pending: "join" });
    expect(html).toContain("Connecting…");
    expect(button(html, "Mute")).toContain("disabled");
    expect(button(html, "Disconnect")).toContain("disabled");
  });

  it("shows a media error as a notice saying what to do, with a retry", () => {
    const html = render({
      state: voice({ mediaActive: false, mediaError: "device_unavailable" }),
    });
    expect(html).toContain("Connected without audio");
    expect(html).toContain('role="alert"');
    expect(html).toContain(
      "Your microphone or speaker isn&#x27;t available. Choose another device.",
    );
    expect(html).toContain(">Try again<");
  });

  it("localizes the media error notice", () => {
    const html = render({
      state: voice({ mediaActive: false, mediaError: "permission_denied" }),
      locale: "tr",
    });
    expect(html).toContain("Hub&#x27;ın mikrofonunu kullanma izni yok.");
    expect(html).toContain(">Yeniden dene<");
    expect(html).toContain("Ses olmadan bağlı");
  });

  it("shows a refused command's own message, the audio refusal included", () => {
    expect(render({ errorCode: "scoped_audio_unavailable" })).toContain(
      "This device&#x27;s microphones and speakers can&#x27;t be listed right now.",
    );
    expect(render({ errorCode: "scoped_audio_unavailable", locale: "tr" })).toContain(
      "Bu cihazın mikrofonları ve hoparlörleri şu anda listelenemiyor.",
    );
  });

  it("shows push to talk's key, whether it transmits, and a global shortcut that fell back", () => {
    expect(render({ state: voice({ pushToTalk: true }) })).toContain("Push to talk: hold `");
    expect(render({ state: voice({ pushToTalk: true, transmitHeld: true }) })).toContain(
      "Transmitting",
    );
    const fallback = render({
      state: voice({ pushToTalk: true }),
      globalShortcutStatus: "failed",
    });
    expect(fallback).toContain("push to talk works only while Hub is focused");
    expect(render({ globalShortcutStatus: "failed" })).not.toContain("only while Hub is focused");
  });
});
