import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedVoiceLink, ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedChannelSidebar, type ScopedSidebarVoice } from "./ScopedChannelSidebar";
import type { ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";
import { scopedVoiceDeviceKey } from "./scopedVoiceModel";

const SPACE_ID = "a".repeat(64);
const LOUNGE_ID = "1".repeat(64);
const STAGE_ID = "2".repeat(64);
const TEXT_ID = "3".repeat(64);
const LOCAL_ACCOUNT_ID = "4".repeat(64);
const FRIEND_ACCOUNT_ID = "5".repeat(64);
const RELAYED_ACCOUNT_ID = "6".repeat(64);
const RETRYING_ACCOUNT_ID = "7".repeat(64);

const entry: ScopedSpaceChannelsEntry = {
  kind: "channels",
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  spaceId: SPACE_ID,
  categories: [],
  channels: [
    {
      channelId: TEXT_ID,
      name: "general",
      mode: "read_write",
      channelType: "text",
      isPrivate: false,
      unreadCount: 0,
      categoryId: null,
      topic: null,
      pinnedCount: 0,
    },
    {
      channelId: LOUNGE_ID,
      name: "lounge",
      mode: "read_write",
      channelType: "voice",
      isPrivate: false,
      unreadCount: 0,
      categoryId: null,
      topic: null,
      pinnedCount: 0,
    },
    {
      channelId: STAGE_ID,
      name: "stage",
      mode: "read_write",
      channelType: "voice",
      isPrivate: false,
      unreadCount: 0,
      categoryId: null,
      topic: null,
      pinnedCount: 0,
    },
  ],
};

function participant(
  accountId: string,
  overrides: Partial<ScopedVoiceParticipant> = {},
): ScopedVoiceParticipant {
  return {
    accountId,
    displayName: null,
    deviceId: accountId.replace(/./g, "d"),
    muted: false,
    deafened: false,
    sinceMs: 1,
    isLocal: false,
    link: { state: "connected", path: "direct", initiator: true },
    blocked: false,
    ...overrides,
  };
}

const LOCAL = participant(LOCAL_ACCOUNT_ID, { isLocal: true, link: null, sinceMs: 5 });
const FRIEND = participant(FRIEND_ACCOUNT_ID, { muted: true, deafened: true });

function voice(overrides: Partial<ScopedSidebarVoice> = {}): ScopedSidebarVoice {
  return {
    participants: { [LOUNGE_ID]: [FRIEND, LOCAL] },
    connectedChannelId: LOUNGE_ID,
    joiningChannelId: null,
    busy: false,
    speaking: new Set(),
    participantName: (item) =>
      item.isLocal ? "You" : item.accountId === FRIEND_ACCOUNT_ID ? "Friend One" : "Someone",
    onJoin: () => {},
    ...overrides,
  };
}

/** The channel-settings gear props (plan slice V9b), defaulted so every
 * existing call below keeps rendering with no gear at all. */
function render(
  sidebarVoice: ScopedSidebarVoice,
  locale: "en" | "tr" = "en",
  channelSettings: {
    channelSettingsChannelId?: string | null;
    onOpenChannelSettings?: ((channelId: string) => void) | null;
  } = {},
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedChannelSidebar
          accountId="acc-1"
          spaceId={SPACE_ID}
          isOwner={false}
          canOpenSettings={false}
          entry={entry}
          activeChannelId={TEXT_ID}
          activeSidePanel={null}
          onOpenMembers={() => {}}
          onOpenSettings={() => {}}
          channelSettingsChannelId={channelSettings.channelSettingsChannelId ?? null}
          onOpenChannelSettings={channelSettings.onOpenChannelSettings ?? null}
          voice={sidebarVoice}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

/** The markup of one participant row, found by the name it shows. */
function participantRow(html: string, name: string): string {
  const row = html
    .split('<li class="scoped-voice-participant"')
    .find((part) => part.includes(`>${name}</span>`));
  if (row === undefined) throw new Error(`no participant is named ${name}`);
  return row.split("</li>")[0] ?? row;
}

/**
 * The join button's own markup for the voice channel named `name`, up to
 * its own closing tag -- so a test can check the settings gear (plan slice
 * V9b), when it renders, is a sibling rather than nested inside it.
 */
function joinButtonMarkup(html: string, name: string): string {
  const button = html.split("<button").find((part) => part.includes(`>${name}<`));
  if (button === undefined) throw new Error(`no join button is named ${name}`);
  return button.split("</button>")[0] ?? button;
}

function withLink(link: ScopedVoiceLink): ScopedSidebarVoice {
  return voice({
    participants: {
      [LOUNGE_ID]: [LOCAL, participant(RELAYED_ACCOUNT_ID, { link })],
    },
  });
}

describe("ScopedChannelSidebar voice channels", () => {
  it("lists voice channels among the text channels as join buttons, not timeline links", () => {
    const html = render(voice({ connectedChannelId: null, participants: {} }));
    expect(html).toContain(`href="/spaces/${SPACE_ID}/channels/${TEXT_ID}"`);
    expect(html).not.toContain(`href="/spaces/${SPACE_ID}/channels/${LOUNGE_ID}"`);
    expect(html).toMatch(/<button[^>]*aria-label="Join voice channel lounge"[^>]*>/);
    expect(html).toMatch(/<button[^>]*aria-label="Join voice channel stage"[^>]*>/);
    expect(html).toContain(">lounge<");
  });

  it("marks the channel this device is in and the one a join is moving to", () => {
    const html = render(voice({ joiningChannelId: STAGE_ID, busy: true }));
    expect(html).toMatch(
      /<button(?=[^>]*data-connected="true")(?=[^>]*aria-label="Voice channel lounge, connected")[^>]*>/,
    );
    expect(html).toMatch(
      /<button(?=[^>]*aria-busy="true")(?=[^>]*aria-label="Joining voice channel stage…")[^>]*>/,
    );
  });

  it("lists each voice channel's participants under it, this device first, with their flags", () => {
    const html = render(voice());
    expect(html).toContain('aria-label="In lounge"');
    expect(html.indexOf(">You</span>")).toBeLessThan(html.indexOf(">Friend One</span>"));
    const friend = participantRow(html, "Friend One");
    expect(friend).toContain('aria-label="Muted"');
    expect(friend).toContain('aria-label="Deafened"');
    expect(participantRow(html, "You")).not.toContain('aria-label="Muted"');
    // Nobody is in stage, so it lists nobody.
    expect(html).not.toContain('aria-label="In stage"');
  });

  it("rings a speaking participant's avatar and says it speaks", () => {
    const html = render(
      voice({ speaking: new Set([scopedVoiceDeviceKey(FRIEND.accountId, FRIEND.deviceId)]) }),
    );
    const friend = participantRow(html, "Friend One");
    expect(friend).toMatch(/class="hub-avatar[^"]*scoped-voice-avatar"[^>]*data-speaking="true"/);
    expect(friend).toContain(">Speaking<");
    const local = participantRow(html, "You");
    expect(local).toContain('data-speaking="false"');
    expect(local).not.toContain(">Speaking<");
  });

  it("warns about a participant reached only through a relay, with a tooltip explaining it", () => {
    const html = render(withLink({ state: "connected", path: "relayed", initiator: false }));
    const row = participantRow(html, "Someone");
    expect(row).toContain("scoped-voice-link-warning");
    expect(row).toContain(
      'aria-label="Connected to Someone through a relay, not directly; audio may lag."',
    );
    expect(row).toContain('tabindex="0"');
  });

  it("shows nothing alarming for a participant still connecting or reconnecting", () => {
    for (const link of [
      { state: "dialing" },
      { state: "awaiting_peer" },
      { state: "retrying", reason: "failed" },
      { state: "connected", path: "direct", initiator: true },
    ] as const) {
      const row = participantRow(render(withLink(link)), "Someone");
      expect(row).not.toContain("scoped-voice-link-warning");
    }
    expect(
      participantRow(render(withLink({ state: "dialing" })), "Someone"),
    ).toContain(">Connecting…<");
    expect(
      participantRow(render(withLink({ state: "retrying", reason: "busy" })), "Someone"),
    ).toContain(">Reconnecting…<");
  });

  it("localizes the voice channel labels", () => {
    const html = render(voice({ connectedChannelId: null }), "tr");
    expect(html).toContain('aria-label="lounge ses kanalına katıl"');
    expect(html).toContain('aria-label="Sesi kapalı"');
  });
});

// Plan slice V9b: a hover gear on a voice channel's row opens its settings
// panel. This project's vitest tests render components with
// `renderToStaticMarkup` (no jsdom or testing-library is configured -- see
// this file's own imports and every other `.test.tsx` in the repo), which
// never invokes `onClick` handlers, so a real click cannot be simulated
// here. What the tests below check instead is everything `renderToStaticMarkup`
// *can* prove about the click contract: the gear exists only when given a
// handler, carries the right accessible name and pressed state, and is a
// separate sibling `<button>` that never nests inside the join button --
// exactly the structural guarantee that makes clicking one unable to also
// trigger the other.
describe("ScopedChannelSidebar voice channel settings gear (plan slice V9b)", () => {
  it("renders no settings gear while the account may not manage channels", () => {
    const html = render(voice({ connectedChannelId: null, participants: {} }));
    expect(html).not.toContain("scoped-voice-channel-settings");
    expect(html).not.toContain("Channel settings for");
  });

  it("renders each voice channel's settings gear after its join button, never nested inside it, once given a handler", () => {
    const html = render(voice({ connectedChannelId: null, participants: {} }), "en", {
      channelSettingsChannelId: LOUNGE_ID,
      onOpenChannelSettings: () => {},
    });
    expect(html).toMatch(/<button[^>]*aria-label="Channel settings for lounge"[^>]*>/);
    expect(html).toMatch(/<button[^>]*aria-label="Channel settings for stage"[^>]*>/);
    // Pressed only for the channel the settings panel currently names.
    expect(html).toMatch(
      /<button(?=[^>]*aria-label="Channel settings for lounge")(?=[^>]*aria-pressed="true")[^>]*>/,
    );
    expect(html).toMatch(
      /<button(?=[^>]*aria-label="Channel settings for stage")(?=[^>]*aria-pressed="false")[^>]*>/,
    );
    // A separate, sibling button -- the join button's own markup contains
    // no trace of the gear.
    expect(joinButtonMarkup(html, "lounge")).not.toContain("Channel settings for lounge");
    expect(joinButtonMarkup(html, "stage")).not.toContain("Channel settings for stage");
  });

  it("localizes the settings gear's accessible name", () => {
    const html = render(voice({ connectedChannelId: null, participants: {} }), "tr", {
      channelSettingsChannelId: null,
      onOpenChannelSettings: () => {},
    });
    expect(html).toContain('aria-label="lounge kanal ayarları"');
    expect(html).toContain('aria-label="stage kanal ayarları"');
  });
});
