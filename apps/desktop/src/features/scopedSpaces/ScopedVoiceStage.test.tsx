import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant, ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import {
  byRole,
  countRole,
  hasPart,
  isChecked,
  isPressed,
  parseMarkup,
  textContent,
} from "../../test/markup";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import {
  ScopedVoiceStageView,
  holdVoicePresence,
  refreshVoicePresence,
  voicePresenceOf,
  type VoiceChannelView,
} from "./ScopedVoiceStage";
import { ScopedVoiceListRow, ScopedVoiceTile } from "./ScopedVoiceTile";
import { scopedVoiceDeviceKey } from "./scopedVoiceModel";
import {
  voiceChannelLiveSince,
  voiceSlowestRoundTrip,
  voiceStageCounts,
  voiceTiles,
} from "./voiceStageModel";

const SPACE_ID = "1".repeat(64);
const LOUNGE_ID = "2".repeat(64);
const GENERAL_ID = "3".repeat(64);
const LOCAL = "a".repeat(64);
const MERT = "b".repeat(64);
const LENA = "c".repeat(64);

function channel(channelId: string, name: string, channelType: "text" | "voice"): ScopedChannelSummary {
  return {
    channelId,
    name,
    mode: "read_write",
    channelType,
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
  };
}

function participant(
  accountId: string,
  sinceMs: number,
  overrides: Partial<ScopedVoiceParticipant> = {},
): ScopedVoiceParticipant {
  return {
    accountId,
    displayName: null,
    deviceId: `${accountId.slice(0, 1)}-device`,
    muted: false,
    deafened: false,
    sinceMs,
    isLocal: false,
    blocked: false,
    link: { state: "connected", path: "direct", initiator: true },
    ...overrides,
  };
}

function voiceState(overrides: Partial<ScopedVoiceState> = {}): ScopedVoiceState {
  return {
    channel: { spaceId: SPACE_ID, channelId: LOUNGE_ID, muted: false, deafened: false },
    mediaActive: true,
    mediaError: null,
    deviceState: "ready",
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
    aiNoiseSuppression: true,
    inputSensitivity: 0,
    call: { forwarded: false, relayingFor: 0, notice: null },
    ...overrides,
  };
}

/** What `useVoiceChannelView` computes once the queries and the voice state have landed. */
function channelView(
  participants: ScopedVoiceParticipant[],
  voice: ScopedVoiceState | null,
  overrides: Partial<VoiceChannelView> = {},
): VoiceChannelView {
  const joined = voice?.channel?.channelId === LOUNGE_ID;
  const tiles = voiceTiles(
    participants,
    joined && voice.mediaActive,
    (item) => (item.isLocal ? "Deniz Aydin" : item.accountId === MERT ? "Mert Kaya" : "Lena Vogel"),
    new Map(),
  );
  return {
    channel: channel(LOUNGE_ID, "Rooftop", "voice"),
    channelNumber: "01",
    spaceName: "Tokyo Crew",
    chatChannel: channel(GENERAL_ID, "general", "text"),
    voice,
    joined,
    joining: false,
    pending: null,
    status: "ready",
    errorCode: null,
    refusalCode: null,
    tiles,
    counts: voiceStageCounts(tiles),
    slowestRttMs: voiceSlowestRoundTrip(tiles),
    liveSinceMs: voiceChannelLiveSince(participants),
    othersOnline: [],
    selfName: "Deniz Aydin",
    ...overrides,
  };
}

function render(
  view: VoiceChannelView,
  { invite = true, locale = "en" }: { invite?: boolean; locale?: "en" | "tr" } = {},
) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceStageView
        view={view}
        spaceId={SPACE_ID}
        channelId={LOUNGE_ID}
        pushToTalkKey="V"
        onInvite={invite ? () => {} : null}
        canStream
        onOpenChat={() => {}}
        onJoin={() => {}}
        onRetryMedia={() => {}}
        onRetryParticipants={() => {}}
      />
    </I18nProvider>,
  );
}

const roster = () => [
  participant(MERT, Date.now() - 600_000),
  participant(LOCAL, Date.now() - 120_000, { isLocal: true, link: null, muted: true }),
  participant(LENA, Date.now() - 300_000, {
    deafened: true,
    link: { state: "connected", path: "relayed", initiator: false },
  }),
];

function crowd(count: number): ScopedVoiceParticipant[] {
  return Array.from({ length: count }, (_, index) =>
    participant(index.toString(16).padStart(64, "f"), 1_000 + index),
  );
}

describe("ScopedVoiceStageView", () => {
  it("heads the stage with the channel, its count, Invite and Chat", () => {
    const html = render(channelView(roster(), voiceState()));
    expect(byRole(html, "heading", "Rooftop")).not.toBeNull();
    expect(html).toContain("Voice \u00b7 3 connected");
    expect(byRole(html, "button", "Invite")).not.toBeNull();
    expect(byRole(html, "button", "Chat: open #general")).not.toBeNull();
    expect(byRole(html, "region", "Rooftop")?.attrs["data-state"]).toBe("joined");
    expect(
      byRole(render(channelView(roster(), voiceState()), { invite: false }), "button", "Invite"),
    ).toBeNull();
  });

  it("draws the tiles in join order with state chips and path lines", () => {
    const html = render(channelView(roster(), voiceState()));
    expect(countRole(html, "listitem")).toBe(3);
    const names = [...html.matchAll(/data-part="name-full"[^>]*>([^<]+)</g)].map((match) => match[1]);
    expect(names).toEqual(["Mert Kaya", "Lena Vogel", "Deniz Aydin"]);
    const text = textContent(parseMarkup(html));
    expect(text).toContain("(you)");
    expect(text).toContain("This device");
    expect(text).toContain("Muted");
    expect(text).toContain("Deafened");
    expect(text).toContain("Listening");
    expect(text).toContain("Through a relay");
    expect(text).toContain("Connected through a relay, not directly; audio may lag.");
    // No latency without a measurement.
    expect(text).not.toMatch(/\d+ ms/);
  });

  it("keeps the concept's arrangement up to four, rows to 25, then the compact list", () => {
    const at = (count: number) => render(channelView(crowd(count), voiceState()));
    expect(byRole(at(4), "region", "Rooftop")?.attrs["data-crowd"]).toBe("few");
    expect(byRole(at(8), "region", "Rooftop")?.attrs["data-crowd"]).toBe("grid");
    expect(countRole(at(25), "listitem")).toBe(25);
    const list = at(26);
    expect(byRole(list, "region", "Rooftop")?.attrs["data-crowd"]).toBe("list");
    expect(hasPart(list, "voice-stage", "list")).toBe(true);
    expect(hasPart(list, "voice-stage", "tiles")).toBe(false);
    expect(countRole(list, "listitem")).toBe(26);
  });

  it("offers the call controls as one toolbar, and says noise suppression while media runs", () => {
    const html = render(
      channelView(
        roster(),
        voiceState({
          channel: { spaceId: SPACE_ID, channelId: LOUNGE_ID, muted: true, deafened: false },
        }),
      ),
    );
    expect(byRole(html, "toolbar", "Call controls")).not.toBeNull();
    expect(isPressed(html, "Mute")).toBe(true);
    expect(isPressed(html, "Deafen")).toBe(false);
    expect(isChecked(html, "Push to talk V")).toBe(false);
    expect(byRole(html, "button", "Leave")).not.toBeNull();
    expect(byRole(html, "button", "Mute")?.attrs["aria-keyshortcuts"]).toBe("Control+Shift+M");
    expect(html).toContain("You&#x27;re muted");
    expect(html).toContain("1 direct \u00b7 1 relay");
    expect(html).toContain("Noise suppression");
    const noMedia = render(channelView(roster(), voiceState({ mediaActive: false })));
    expect(noMedia).not.toContain("Noise suppression");
  });

  it("says what is true about encryption and the codec, abbreviations in full, never a bitrate", () => {
    const html = render(channelView(roster(), voiceState()));
    // The title chip reads "E2EE" and says the full phrase.
    expect(hasPart(html, "voice-stage", "e2ee-chip")).toBe(true);
    expect(textContent(parseMarkup(html))).toContain("End-to-end encrypted");
    // The footer's part: "E2EE audio" drawn, the full phrase for assistive technology.
    expect(hasPart(html, "voice-stage-bar", "status-e2ee")).toBe(true);
    expect(html).toMatch(/data-part="e2ee-short" aria-hidden="true" class="hub-has-scope hub-scope-voice-stage-bar hub-has-part hub-part-e2ee-short">E2EE audio</);
    // The links chip: "Encrypted" and the link counts.
    expect(html).toMatch(/data-part="links-e2ee" class="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-e2ee">Encrypted/);
    // Opus at 48 kHz is a protocol constant; the adaptive bitrate is never claimed.
    expect(html).toContain("Opus 48 kHz");
    expect(html).not.toMatch(/kbps|bitrate/i);
  });

  it("keeps the controls focusable while a command runs", () => {
    const html = render(channelView(roster(), voiceState(), { pending: "flags" }));
    const mute = byRole(html, "button", "Mute");
    expect(mute?.attrs["aria-disabled"]).toBe("true");
    expect(mute !== null && "disabled" in mute.attrs).toBe(false);
  });

  it("calls nobody listening without media, and shows participants read-only while not joined", () => {
    const noMedia = render(channelView(roster(), voiceState({ mediaActive: false })));
    expect(textContent(parseMarkup(noMedia))).not.toContain("Listening");
    const html = render(
      channelView(
        roster().map((item) => ({ ...item, isLocal: false, link: null })),
        null,
      ),
    );
    expect(byRole(html, "region", "Rooftop")?.attrs["data-state"]).toBe("not-joined");
    expect(byRole(html, "button", "Join voice")).not.toBeNull();
    expect(byRole(html, "toolbar", "Call controls")).toBeNull();
    expect(textContent(parseMarkup(html))).not.toContain("Listening");
  });

  it("shows the empty state only for a loaded empty channel", () => {
    const html = render(channelView([], null));
    expect(byRole(html, "region", "Rooftop")?.attrs["data-state"]).toBe("empty");
    expect(html).toContain("Nobody&#x27;s here yet.");
    const loading = render(channelView([], null, { status: "loading" }));
    expect(loading).not.toContain("Nobody&#x27;s here yet.");
    expect(loading).not.toContain("0 connected");
  });

  it("says when the participants could not be read, with Retry, and never calls the channel empty", () => {
    const html = render(
      channelView([], null, { status: "error", errorCode: "scoped_network_unavailable" }),
    );
    expect(byRole(html, "region", "Rooftop")?.attrs["data-state"]).toBe("error");
    expect(html).toContain("Who is in this channel couldn&#x27;t be loaded.");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(html).not.toContain("Nobody&#x27;s here yet.");
    expect(html).not.toContain("0 connected");
  });

  it("shows a media error as a plain callout: the voice panel carries the one alert", () => {
    const html = render(
      channelView(roster(), voiceState({ mediaActive: false, mediaError: "device_busy" })),
    );
    expect(html).toContain("Another app is using your audio device.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(byRole(html, "alert")).toBeNull();
  });

  it("names the members online but not in the call", () => {
    const html = render(
      channelView(roster(), voiceState(), {
        othersOnline: [
          { accountId: "k".repeat(64), name: "Kenji Mori" },
          { accountId: "s".repeat(64), name: "Selin Arslan" },
          { accountId: "y".repeat(64), name: "Yuki Tanaka" },
        ],
      }),
    );
    expect(html).toContain("Kenji, Selin, and 1 more are on this line");
  });

  it("localizes the stage", () => {
    const html = render(channelView(roster(), voiceState()), { locale: "tr" });
    expect(html).toContain("Ses \u00b7 3 ba\u011fl\u0131");
    expect(byRole(html, "toolbar", "G\u00f6r\u00fc\u015fme denetimleri")).not.toBeNull();
    expect(byRole(html, "button", "Ayr\u0131l")).not.toBeNull();
  });
});

describe("ScopedVoiceTile", () => {
  const [tile] = voiceTiles([participant(MERT, 1)], true, () => "Mert Kaya", new Map());
  const [ownTile] = voiceTiles(
    [participant(LOCAL, 1, { isLocal: true, link: null })],
    true,
    () => "Deniz Aydin",
    new Map(),
  );

  function renderTile(speaking: boolean) {
    if (tile === undefined) throw new Error("no tile");
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedVoiceTile tile={tile} speaking={speaking} />
      </I18nProvider>,
    );
  }

  // Test round 1, T12: right-click (or the Menu key) on a tile opens the person's menu.
  it("is a stop of the keyboard for the person's menu, except this device's own tile", () => {
    if (tile === undefined || ownTile === undefined) throw new Error("no tile");
    const rootTag = (html: string) => html.match(/<li[^>]*data-scope="voice-tile"[^>]*>/)?.[0] ?? "";
    expect(rootTag(renderTile(false))).toContain('tabindex="0"');
    const own = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedVoiceTile tile={ownTile} speaking={false} />
      </I18nProvider>,
    );
    expect(rootTag(own)).not.toContain("tabindex");
  });

  it("says Speaking from the speaking flag and keeps its ripple and level nodes mounted", () => {
    const quiet = renderTile(false);
    const speaking = renderTile(true);
    expect(quiet).toMatch(/data-state="listening"/);
    expect(speaking).toMatch(/data-state="speaking"/);
    expect(textContent(parseMarkup(speaking))).toContain("Speaking");
    for (const html of [quiet, speaking]) {
      expect(hasPart(html, "voice-tile", "ripples")).toBe(true);
      expect(hasPart(html, "voice-tile", "level")).toBe(true);
    }
  });
});

// T13 (screen sharing): a device that shares wears the LIVE badge under its avatar.
describe("a voice tile of a device that shares its screen", () => {
  const liveKeys = (...people: ScopedVoiceParticipant[]) =>
    new Set(people.map((item) => scopedVoiceDeviceKey(item.accountId, item.deviceId)));
  const mert = participant(MERT, 1);
  const own = participant(LOCAL, 2, { isLocal: true, link: null });
  const blocked = participant(LENA, 3, { blocked: true });

  function renderLive(
    person: ScopedVoiceParticipant,
    { live = true, locale = "en" }: { live?: boolean; locale?: "en" | "tr" } = {},
    row = false,
  ) {
    const [tile] = voiceTiles(
      [person],
      true,
      () => (person.isLocal ? "Deniz Aydin" : person.blocked ? "Lena Vogel" : "Mert Kaya"),
      new Map(),
      live ? liveKeys(person) : new Set(),
    );
    if (tile === undefined) throw new Error("no tile");
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        {row ? (
          <ScopedVoiceListRow tile={tile} speaking={false} onWatch={() => {}} />
        ) : (
          <ScopedVoiceTile tile={tile} speaking={false} onWatch={() => {}} />
        )}
      </I18nProvider>,
    );
  }

  it("wears the LIVE badge under its avatar, one button to watch, and marks the tile live", () => {
    const html = renderLive(mert);
    expect(byRole(html, "button", "Watch Mert Kaya's screen")).not.toBeNull();
    expect(hasPart(html, "voice-tile", "live")).toBe(true);
    expect(html.match(/<li[^>]*data-scope="voice-tile"[^>]*>/)?.[0]).toContain("data-live");
  });

  it("has no badge while the device does not share", () => {
    const html = renderLive(mert, { live: false });
    expect(hasPart(html, "voice-tile", "live")).toBe(false);
    expect(hasPart(html, "live-badge", "root")).toBe(false);
    expect(html.match(/<li[^>]*data-scope="voice-tile"[^>]*>/)?.[0]).not.toContain("data-live");
  });

  it("shows this device's own share as a sign that says so, never a Watch", () => {
    const html = renderLive(own);
    expect(byRole(html, "img", "You're live")).not.toBeNull();
    expect(byRole(html, "button", "Watch Deniz Aydin's screen")).toBeNull();
  });

  it("shows a blocked person's share as a sign with no Watch", () => {
    const html = renderLive(blocked);
    expect(byRole(html, "img", "Lena Vogel is live")).not.toBeNull();
    expect(byRole(html, "button", "Watch Lena Vogel's screen")).toBeNull();
  });

  it("is a badge of the compact list's row too, in the small size", () => {
    const html = renderLive(mert, {}, true);
    const button = byRole(html, "button", "Watch Mert Kaya's screen");
    expect(button?.attrs["data-size"]).toBe("sm");
    expect(hasPart(renderLive(mert, { live: false }, true), "live-badge", "root")).toBe(false);
  });

  it("is written in Turkish when the app is", () => {
    const turkish = renderLive(mert, { locale: "tr" });
    const name = "Mert Kaya ki\u015fisinin ekran\u0131n\u0131 izle";
    expect(byRole(turkish, "button", name)).not.toBeNull();
  });
});

describe("voice presence", () => {
  const document = {
    visibilityState: "visible",
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  };
  let resolvers: Array<(value: unknown) => void> = [];

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("document", document);
    resolvers = [];
    invoke.mockReset();
    invoke.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvers.push(resolve);
        }),
    );
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const answer = (rttMs: number) => ({
    members: [{ accountId: MERT, online: true, lastSeenMs: null, link: { path: "direct", rttMs } }],
    sharing: true,
  });

  it("asks once per Space at a time, and once more after a change during a request", async () => {
    const release = holdVoicePresence(SPACE_ID);
    refreshVoicePresence(SPACE_ID);
    refreshVoicePresence(SPACE_ID);
    refreshVoicePresence(SPACE_ID);
    expect(invoke).toHaveBeenCalledTimes(1);
    resolvers[0]?.(answer(20));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(voicePresenceOf(SPACE_ID).links.get(MERT)?.rttMs).toBe(20);
    resolvers[1]?.(answer(30));
    await vi.waitFor(() => expect(voicePresenceOf(SPACE_ID).links.get(MERT)?.rttMs).toBe(30));
    release();
  });

  it("keeps each Space's answer when requests for two Spaces overlap", async () => {
    const other = "9".repeat(64);
    const releaseA = holdVoicePresence(SPACE_ID);
    const releaseB = holdVoicePresence(other);
    refreshVoicePresence(SPACE_ID);
    refreshVoicePresence(other);
    resolvers[1]?.(answer(50));
    resolvers[0]?.(answer(10));
    await vi.waitFor(() => expect(voicePresenceOf(SPACE_ID).links.get(MERT)?.rttMs).toBe(10));
    expect(voicePresenceOf(other).links.get(MERT)?.rttMs).toBe(50);
    releaseA();
    releaseB();
  });

  it("refreshes every 15 s while held and visible, never while hidden, and stops when released", async () => {
    const release = holdVoicePresence(SPACE_ID);
    vi.advanceTimersByTime(15_000);
    expect(invoke).toHaveBeenCalledTimes(1);
    resolvers[0]?.(answer(12));
    await vi.waitFor(() => expect(voicePresenceOf(SPACE_ID).links.size).toBe(1));
    document.visibilityState = "hidden";
    vi.advanceTimersByTime(15_000);
    expect(invoke).toHaveBeenCalledTimes(1);
    document.visibilityState = "visible";
    release();
    expect(voicePresenceOf(SPACE_ID).links.size).toBe(0);
    vi.advanceTimersByTime(60_000);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("drops an answer that lands after the Space was released", async () => {
    const release = holdVoicePresence(SPACE_ID);
    refreshVoicePresence(SPACE_ID);
    release();
    resolvers[0]?.(answer(99));
    await Promise.resolve();
    await Promise.resolve();
    expect(voicePresenceOf(SPACE_ID).links.size).toBe(0);
  });
});
