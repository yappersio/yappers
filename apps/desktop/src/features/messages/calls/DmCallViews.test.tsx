import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import {
  DM_CALL_OUTCOMES,
  type DmCallLogEntry,
  type DmCallOutcome,
} from "../../../bridge/dmCallsBridge";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart, isPressed, parseMarkup, textContent } from "../../../test/markup";

import { DmCallButtonView } from "./DmCallButton";
import { DmCallIncomingCard } from "./DmCallIncomingCard";
import { DmCallLine } from "./DmCallLine";
import { DmCallPanel, DmCallPanelContainer } from "./DmCallPanel";
import { DmCallStage } from "./DmCallStage";
import { dmCallDisplay, type DmCallButtonState, type DmHeldStage } from "./dmCallModel";

const PEER = "a".repeat(64);
const ME = "b".repeat(64);
const CALL_ID = "c".repeat(32);
const ACCEPT_AIKO = "Accept the call from Aiko Tanaka";
const DECLINE_AIKO = "Decline the call from Aiko Tanaka";

function markup(node: React.ReactNode, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        {node}
      </I18nProvider>
    </MemoryRouter>,
  );
}

/** Disabled the focusable way: `aria-disabled`, never the native attribute that drops focus. */
function isDisabled(html: string, name: string): boolean {
  const node = byRole(html, "button", name);
  if (node === null) throw new Error(`no button is named ${name}`);
  expect("disabled" in node.attrs).toBe(false);
  return node.attrs["aria-disabled"] === "true";
}

/** The button's `aria-busy`, the way a button that shows its command running says so. */
function isBusy(html: string, name: string): boolean {
  const node = byRole(html, "button", name);
  if (node === null) throw new Error(`no button is named ${name}`);
  return node.attrs["aria-busy"] === "true";
}

describe("DmCallIncomingCard", () => {
  function card(
    props: Partial<Parameters<typeof DmCallIncomingCard>[0]> = {},
    locale?: "en" | "tr",
  ) {
    return markup(
      <DmCallIncomingCard
        peerAccountId={PEER}
        video={false}
        name="Aiko Tanaka"
        leaves={null}
        pending={null}
        onAccept={() => {}}
        onDecline={() => {}}
        {...props}
      />,
      locale,
    );
  }

  it("shows the caller with Accept and Decline, named after them", () => {
    const html = card();
    expect(byRole(html, "region", "Incoming call")).not.toBeNull();
    expect(html).toContain("Aiko Tanaka");
    expect(html).toContain("Incoming voice call");
    expect(isDisabled(html, ACCEPT_AIKO)).toBe(false);
    expect(isDisabled(html, DECLINE_AIKO)).toBe(false);
    expect(html).not.toContain("Accepting leaves");
  });

  it("says accepting leaves the voice channel the device is in", () => {
    expect(card({ leaves: { channelName: "Lounge", stopsStream: false } })).toContain(
      "Accepting leaves Lounge",
    );
    expect(card({ leaves: { channelName: null, stopsStream: false } })).toContain(
      "Accepting leaves your voice channel",
    );
  });

  it("says accepting stops the screen share going in that channel too", () => {
    expect(card({ leaves: { channelName: "Lounge", stopsStream: true } })).toContain(
      "Accepting leaves Lounge and stops your stream",
    );
    expect(card({ leaves: { channelName: null, stopsStream: true } })).toContain(
      "Accepting leaves your voice channel and stops your stream",
    );
    const turkish = card({ leaves: { channelName: "Lounge", stopsStream: true } }, "tr");
    expect(turkish).toContain(
      "Kabul edersen Lounge kanalından çıkarsın ve yayının durur",
    );
  });

  it("waits on a command in flight: both controls disabled, the running one busy", () => {
    const accepting = card({ pending: "accept" });
    expect(isDisabled(accepting, ACCEPT_AIKO)).toBe(true);
    expect(isDisabled(accepting, DECLINE_AIKO)).toBe(true);
    expect(isBusy(accepting, ACCEPT_AIKO)).toBe(true);
    expect(isBusy(accepting, DECLINE_AIKO)).toBe(false);
    const declining = card({ pending: "decline" });
    expect(isBusy(declining, DECLINE_AIKO)).toBe(true);
    expect(isBusy(declining, ACCEPT_AIKO)).toBe(false);
  });

  it("speaks Turkish", () => {
    const html = card({ leaves: { channelName: "Lounge", stopsStream: false } }, "tr");
    expect(html).toContain("Gelen sesli arama");
    expect(html).toContain("Kabul edersen Lounge kanalından çıkarsın");
    expect(
      byRole(html, "button", "Aiko Tanaka kişisinin aramasını kabul et"),
    ).not.toBeNull();
  });
});

describe("DmCallStage", () => {
  function stage(
    held: DmHeldStage,
    props: Partial<Parameters<typeof DmCallStage>[0]> = {},
    locale?: "en" | "tr",
  ) {
    return markup(
      <DmCallStage
        stage={held}
        display={dmCallDisplay(held, props.mediaError ?? null)}
        self={{ accountId: ME, name: "Deniz" }}
        peer={{ accountId: PEER, name: "Aiko Tanaka" }}
        connectedAtMs={held === "in_call" ? 1_000 : null}
        speakers={[]}
        muted={false}
        deafened={false}
        mediaError={null}
        pending={null}
        onToggleMute={() => {}}
        onToggleDeafen={() => {}}
        onHangUp={() => {}}
        onRetryMedia={() => {}}
        {...props}
      />,
      locale,
    );
  }

  it.each<[DmHeldStage, string]>([
    ["calling", "Calling…"],
    ["ringing", "Ringing…"],
    ["connecting", "Connecting…"],
    ["in_call", "In call"],
  ])("says what a call in stage %s is doing", (held, words) => {
    const html = stage(held);
    expect(byRole(html, "region", "Voice call with Aiko Tanaka")).not.toBeNull();
    expect(textContent(byRole(html, "status") ?? parseMarkup(""))).toContain(words);
    expect(html).toContain("Deniz");
    expect(html).toContain("Aiko Tanaka");
  });

  it("gives the friend the pulsing ring while the call rings out, and not before or after", () => {
    const ringing = (html: string) =>
      (html.match(/data-part="ring" data-state="on"/gu) ?? []).length;
    expect(ringing(stage("calling"))).toBe(1);
    expect(ringing(stage("ringing"))).toBe(1);
    expect(ringing(stage("connecting"))).toBe(0);
    expect(ringing(stage("in_call"))).toBe(0);
  });

  it("offers Cancel while the call rings out and Hang up once it does not", () => {
    expect(byRole(stage("calling"), "button", "Cancel the call to Aiko Tanaka")).not.toBeNull();
    expect(byRole(stage("ringing"), "button", "Cancel the call to Aiko Tanaka")).not.toBeNull();
    expect(byRole(stage("connecting"), "button", "Hang up on Aiko Tanaka")).not.toBeNull();
    expect(byRole(stage("in_call"), "button", "Hang up on Aiko Tanaka")).not.toBeNull();
  });

  it("shows how long the call has run only once it runs", () => {
    expect(hasPart(stage("in_call"), "dm-call", "clock")).toBe(true);
    expect(hasPart(stage("calling"), "dm-call", "clock")).toBe(false);
  });

  it("shows mute and deafen as pressed toggles", () => {
    const html = stage("in_call", { muted: true, deafened: true });
    expect(isPressed(html, "Mute")).toBe(true);
    expect(isPressed(html, "Deafen")).toBe(true);
    const idle = stage("in_call");
    expect(isPressed(idle, "Mute")).toBe(false);
    expect(isPressed(idle, "Deafen")).toBe(false);
  });

  it("waits on a command in flight, and shows the hang-up as the one running", () => {
    const html = stage("in_call", { pending: "hangUp" });
    expect(isDisabled(html, "Mute")).toBe(true);
    expect(isDisabled(html, "Deafen")).toBe(true);
    expect(isDisabled(html, "Hang up on Aiko Tanaka")).toBe(true);
    expect(isBusy(html, "Hang up on Aiko Tanaka")).toBe(true);
  });

  it("says a media error in the voice channel's words, with Try again, and no audio", () => {
    const html = stage("in_call", { mediaError: "device_unavailable" });
    expect(textContent(byRole(html, "alert") ?? parseMarkup(""))).toContain(
      "Your microphone or speaker isn't available.",
    );
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(html).toContain("Connected without audio");
    expect(byRole(stage("in_call"), "alert")).toBeNull();
  });

  it("speaks Turkish", () => {
    const html = stage("calling", {}, "tr");
    expect(html).toContain("Aranıyor…");
    expect(
      byRole(html, "button", "Aiko Tanaka kişisine aramayı iptal et"),
    ).not.toBeNull();
  });
});

describe("DmCallPanel", () => {
  function panel(
    held: DmHeldStage,
    props: Partial<Parameters<typeof DmCallPanel>[0]> = {},
    locale?: "en" | "tr",
  ) {
    return markup(
      <DmCallPanel
        stage={held}
        display={dmCallDisplay(held, props.mediaError ?? null)}
        peerName="Aiko Tanaka"
        connectedAtMs={held === "in_call" ? 1_000 : null}
        muted={false}
        deafened={false}
        mediaError={null}
        pending={null}
        pushToTalk={false}
        transmitHeld={false}
        pushToTalkKey="`"
        onOpenConversation={() => {}}
        onToggleMute={() => {}}
        onToggleDeafen={() => {}}
        onHangUp={() => {}}
        onRetryMedia={() => {}}
        {...props}
      />,
      locale,
    );
  }

  it.each<[DmHeldStage, string, string]>([
    ["calling", "Calling Aiko Tanaka…", "joining"],
    ["ringing", "Ringing Aiko Tanaka…", "joining"],
    ["connecting", "Connecting to Aiko Tanaka…", "joining"],
    ["in_call", "In call with Aiko Tanaka", "connected"],
  ])("says stage %s as the voice panel says its own", (held, words, state) => {
    const html = panel(held);
    expect(byRole(html, "region", "Voice call")?.attrs["data-state"]).toBe(state);
    expect(textContent(byRole(html, "status") ?? parseMarkup(""))).toContain(words);
    expect(byRole(html, "button", "Open the conversation with Aiko Tanaka")).not.toBeNull();
  });

  it("offers the same controls as Space voice, and ends the call", () => {
    const html = panel("in_call");
    expect(isPressed(html, "Mute")).toBe(false);
    expect(isPressed(html, "Deafen")).toBe(false);
    expect(byRole(html, "button", "Voice settings")).not.toBeNull();
    expect(byRole(html, "button", "Hang up on Aiko Tanaka")).not.toBeNull();
    expect(byRole(panel("calling"), "button", "Cancel the call to Aiko Tanaka")).not.toBeNull();
  });

  it("keeps mute and deafen pressed, and waits while a command runs", () => {
    const html = panel("in_call", { muted: true, deafened: true, pending: "flags" });
    expect(isPressed(html, "Mute")).toBe(true);
    expect(isPressed(html, "Deafen")).toBe(true);
    expect(isDisabled(html, "Mute")).toBe(true);
    expect(isDisabled(html, "Hang up on Aiko Tanaka")).toBe(true);
  });

  it("shows the media error in the notice line with Try again, and the state as no audio", () => {
    const html = panel("in_call", { mediaError: "permission_denied" });
    expect(byRole(html, "region", "Voice call")?.attrs["data-state"]).toBe("no_audio");
    expect(textContent(byRole(html, "alert") ?? parseMarkup(""))).toContain("can't use your microphone");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    // Without an error the alert region stays mounted and empty, so a notice is announced.
    expect(textContent(byRole(panel("in_call"), "alert") ?? parseMarkup("x"))).toBe("");
  });

  it("shows push-to-talk's key and whether it transmits", () => {
    expect(panel("in_call", { pushToTalk: true })).toContain("Push to talk: hold `");
    expect(panel("in_call", { pushToTalk: true, transmitHeld: true })).toContain("Transmitting");
    expect(panel("in_call")).not.toContain("Push to talk");
  });

  it("shows nothing at all while the device is in no call", () => {
    expect(markup(<DmCallPanelContainer accountId="acc-1" />)).toBe("");
  });

  it("speaks Turkish", () => {
    const html = panel("in_call", {}, "tr");
    expect(textContent(byRole(html, "status") ?? parseMarkup(""))).toContain(
      "Aiko Tanaka ile aramadasın",
    );
  });
});

describe("DmCallLine", () => {
  function entry(outcome: DmCallOutcome, overrides: Partial<DmCallLogEntry> = {}): DmCallLogEntry {
    return {
      callId: CALL_ID,
      peerAccountId: PEER,
      video: false,
    direction: "incoming",
      outcome,
      startedAtMs: 1_000,
      connectedAtMs: null,
      endedAtMs: 2_000,
      durationMs: 0,
      ...overrides,
    };
  }
  const line = (value: DmCallLogEntry, locale?: "en" | "tr") =>
    markup(<DmCallLine entry={value} timeLabel="18:02" />, locale);

  it("says a completed call with its length, as in 'Call, 12:04'", () => {
    const html = line(entry("completed", { durationMs: 724_000, connectedAtMs: 1_500 }));
    expect(html).toContain("Call, 12:04");
    expect(html).toContain("18:02");
    expect(line(entry("completed", { durationMs: 3_727_000 }))).toContain("Call, 1:02:07");
  });

  it("says a missed call and a declined one, as the brief words them", () => {
    expect(line(entry("missed"))).toContain("Missed call");
    expect(line(entry("declined", { direction: "outgoing" }))).toContain("Declined");
    expect(line(entry("declined", { direction: "incoming" }))).toContain("You declined");
  });

  it.each(DM_CALL_OUTCOMES)("gives outcome %s a line that reads, in both directions", (outcome) => {
    for (const direction of ["incoming", "outgoing"] as const) {
      const html = line(entry(outcome, { direction }));
      expect(textContent(parseMarkup(html)).trim().length).toBeGreaterThan(5);
      expect(html).toContain(`data-outcome="${outcome}"`);
    }
  });

  it("tints a call nobody took or that broke, and only such a call", () => {
    expect(line(entry("missed"))).toContain("data-attention");
    expect(line(entry("failed"))).toContain("data-attention");
    expect(line(entry("busy", { direction: "incoming" }))).toContain("data-attention");
    expect(line(entry("completed"))).not.toContain("data-attention");
    expect(line(entry("declined"))).not.toContain("data-attention");
  });

  it("speaks Turkish", () => {
    expect(line(entry("missed"), "tr")).toContain("Cevapsız arama");
    expect(line(entry("completed", { durationMs: 724_000 }), "tr")).toContain("Arama, 12:04");
  });
});

describe("DmCallButtonView", () => {
  const button = (state: DmCallButtonState) =>
    markup(<DmCallButtonView video={false} state={state} name="Aiko Tanaka" onStart={() => {}} />);

  it("starts a call when nothing is in the way", () => {
    expect(isDisabled(button("ready"), "Start a voice call with Aiko Tanaka")).toBe(false);
  });

  it("waits on a command in flight (a double click starts one call)", () => {
    expect(isDisabled(button("pending"), "Start a voice call with Aiko Tanaka")).toBe(true);
  });

  it("is disabled offline, and says why", () => {
    expect(isDisabled(button("offline"), "Calls need a connection")).toBe(true);
  });

  it.each<[DmCallButtonState, string]>([
    ["calling", "Calling Aiko Tanaka…"],
    ["incoming", "Aiko Tanaka is calling you"],
    ["in_call", "In a call with Aiko Tanaka"],
  ])("says %s and waits", (state, label) => {
    expect(isDisabled(button(state), label)).toBe(true);
    expect(byRole(button(state), "button", label)?.attrs["data-call-state"]).toBe(state);
  });

  it("speaks Turkish", () => {
    const html = markup(
      <DmCallButtonView video={false} state="ready" name="Aiko Tanaka" onStart={() => {}} />,
      "tr",
    );
    expect(byRole(html, "button", "Aiko Tanaka kişisini sesli ara")).not.toBeNull();
  });
});
