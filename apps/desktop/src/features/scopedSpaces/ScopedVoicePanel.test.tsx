import { setOsOnline } from "../../app/shell/connectivityModel";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart, isPressed, parseMarkup, textContent } from "../../test/markup";

import { ScopedVoicePanel, ScopedVoicePanelContainer } from "./ScopedVoicePanel";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import type { ScopedVoiceCommand } from "./scopedVoiceStore";

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);

function voice(overrides: Partial<ScopedVoiceState> = {}): ScopedVoiceState {
  return {
    channel: { joinId: "1".repeat(32), video: false, canShare: true,
      spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: false, deafened: false },
    mediaActive: true,
    mediaError: null,
    deviceState: "ready",
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    aiNoiseSuppression: true,
    inputSensitivity: 0,
    systemEcho: null,
    call: { forwarded: false, relayingFor: 0, notice: null },
    ...overrides,
  };
}

function render({
  state = voice(),
  pending = null,
  errorCode = null,
  globalShortcutStatus = "inactive",
  slowestRttMs = null,
  speaking = false,
  channelName = "lounge",
  spaceName = "Friends",
  locale = "en",
}: {
  state?: ScopedVoiceState;
  pending?: ScopedVoiceCommand | null;
  errorCode?: string | null;
  globalShortcutStatus?: ScopedVoiceGlobalShortcutStatus;
  slowestRttMs?: number | null;
  speaking?: boolean;
  channelName?: string | null;
  spaceName?: string | null;
  locale?: "en" | "tr";
} = {}) {
  const channel = state.channel;
  if (channel === null) throw new Error("the panel shows only in a voice channel");
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoicePanel
        voice={state}
        channel={channel}
        channelName={channelName}
        spaceName={spaceName}
        pending={pending}
        errorCode={errorCode}
        pushToTalkKey="`"
        globalShortcutStatus={globalShortcutStatus}
        slowestRttMs={slowestRttMs}
        speaking={speaking}
        selfSinceMs={null}
        onOpenStage={() => {}}
        onToggleMute={() => {}}
        onToggleDeafen={() => {}}
        onLeave={() => {}}
        onRetryMedia={() => {}}
        onTryAnotherRoute={() => {}}
      />
    </I18nProvider>,
  );
}


/** Disabled the focusable way: `aria-disabled`, never the native attribute that drops focus to the body. */
function isDisabled(html: string, name: string): boolean {
  const node = byRole(html, "button", name);
  if (node === null) throw new Error(`no button is named ${name}`);
  expect("disabled" in node.attrs).toBe(false);
  return node.attrs["aria-disabled"] === "true";
}

describe("ScopedVoicePanelContainer", () => {
  it("shows no panel while this device is in no voice channel", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedVoicePanelContainer accountId="acc-1" spaces={[]} />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toBe("");
  });
});

describe("ScopedVoicePanel", () => {
  it("says voice is connected, where, and offers mute, deafen, settings and leave", () => {
    const html = render();
    expect(byRole(html, "region", "Voice")).not.toBeNull();
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("connected");
    expect(html).toContain("Voice connected");
    expect(byRole(html, "button", "lounge / Friends. Open the voice stage")).not.toBeNull();
    expect(isPressed(html, "Mute")).toBe(false);
    expect(isPressed(html, "Deafen")).toBe(false);
    expect(byRole(html, "button", "Voice settings")?.attrs["aria-haspopup"]).toBe("dialog");
    expect(isDisabled(html, "Leave")).toBe(false);
    // The one alert region stays mounted, empty, so a notice is announced when it lands.
    expect(textContent(byRole(html, "alert") ?? parseMarkup("x"))).toBe("");
  });

  it("names the Space alone while the channel's name is not loaded", () => {
    const html = render({ channelName: null });
    expect(byRole(html, "button", "Friends. Open the voice stage")).not.toBeNull();
  });

  it("marks mute and deafen pressed while they are on", () => {
    const html = render({
      state: voice({
        channel: { joinId: "1".repeat(32), video: false, canShare: true,
          spaceId: SPACE_ID, channelId: CHANNEL_ID, muted: true, deafened: true },
      }),
    });
    expect(isPressed(html, "Mute")).toBe(true);
    expect(isPressed(html, "Deafen")).toBe(true);
  });

  it("waits while a command runs, and says it is connecting during a join", () => {
    const html = render({ pending: "join" });
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("joining");
    expect(html).toContain("Connecting\u2026");
    expect(isDisabled(html, "Mute")).toBe(true);
    expect(isDisabled(html, "Leave")).toBe(true);
  });

  it("shows a media error as a notice saying what to do, with a retry", () => {
    const html = render({
      state: voice({ mediaActive: false, mediaError: "device_unavailable" }),
    });
    expect(html).toContain("Connected without audio");
    expect(countRole(html, "alert")).toBe(1);
    expect(textContent(byRole(html, "alert") ?? parseMarkup(""))).toContain(
      "Choose another device.",
    );
    expect(byRole(html, "region", "Voice")?.attrs["data-state"]).toBe("no_audio");
    expect(html).toContain(
      "Your microphone or speaker isn&#x27;t available. Choose another device.",
    );
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("shows one call-level Reconnecting state while every link is down", () => {
    const html = render({
      state: voice({ call: { forwarded: false, relayingFor: 0, notice: "links_down" } }),
    });
    expect(countRole(html, "alert")).toBe(1);
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("reconnecting");
    expect(html).toContain("Connection lost, reconnecting…");
    expect(html).not.toContain("Voice connected");
    expect(textContent(byRole(html, "alert") ?? parseMarkup(""))).toBe("");
  });

  it("does not say Voice connected while the device is offline", () => {
    setOsOnline(false);
    try {
      const html = render();
      expect(byRole(html, "status")?.attrs["data-state"]).toBe("reconnecting");
      expect(html).toContain("Connection lost, reconnecting…");
      expect(html).not.toContain("Voice connected");
    } finally {
      setOsOnline(true);
    }
    expect(render()).toContain("Voice connected");
  });

  it("localizes the media error notice and the controls", () => {
    const html = render({
      state: voice({ mediaActive: false, mediaError: "permission_denied" }),
      locale: "tr",
    });
    expect(html).toContain("Yappers&#x27;ın mikrofon izni yok.");
    expect(byRole(html, "button", "Tekrar dene")).not.toBeNull();
    expect(html).toContain("Ses olmadan ba\u011fl\u0131");
    expect(byRole(html, "button", "Çık")).not.toBeNull();
  });

  it("shows a refused command's own message, the audio refusal included", () => {
    expect(render({ errorCode: "scoped_audio_unavailable" })).toContain(
      "No microphone or speaker found.",
    );
    expect(render({ errorCode: "scoped_audio_unavailable", locale: "tr" })).toContain(
      "Mikrofon ve hoparlörler bulunamadı.",
    );
  });

  it("holds push to talk's key or Transmitting in the reserved line, and a global shortcut that fell back", () => {
    expect(hasPart(render(), "voice-panel", "line")).toBe(true);
    expect(render({ state: voice({ pushToTalk: true }) })).toContain("Push to talk: hold `");
    expect(render({ state: voice({ pushToTalk: true, transmitHeld: true }) })).toContain(
      "Transmitting",
    );
    const fallback = render({
      state: voice({ pushToTalk: true }),
      globalShortcutStatus: "failed",
    });
    expect(fallback).toContain("it works only in Yappers");
    expect(render({ globalShortcutStatus: "failed" })).not.toContain("works only in Yappers");
  });

  it("shows the slowest measured round trip only when presence measured one", () => {
    expect(hasPart(render(), "voice-panel", "ping")).toBe(false);
    const html = render({ slowestRttMs: 42 });
    expect(byRole(html, "img", "Slowest round trip in this call: 42 ms")).not.toBeNull();
  });

  it("moves the signal bars only while someone speaks", () => {
    const signal = (html: string) =>
      /data-part="signal"[^>]*/.exec(html)?.[0].includes("data-speaking") ?? false;
    expect(signal(render())).toBe(false);
    expect(signal(render({ speaking: true }))).toBe(true);
  });
});
