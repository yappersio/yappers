import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceLink, ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { byRole, countRole, hasPart } from "../../test/markup";

import { ScopedVoiceChannelItem, voiceParticipantFlags } from "./ScopedVoiceChannelItem";
import { scopedVoiceDeviceKey } from "./scopedVoiceModel";

const LOUNGE_ID = "1".repeat(64);
const LOCAL_ACCOUNT_ID = "4".repeat(64);
const FRIEND_ACCOUNT_ID = "5".repeat(64);
const RELAYED_ACCOUNT_ID = "6".repeat(64);
const RETRYING_ACCOUNT_ID = "7".repeat(64);

const lounge: ScopedChannelSummary = {
  channelId: LOUNGE_ID,
  name: "lounge",
  mode: "read_write",
  channelType: "voice",
  isPrivate: false,
  unreadCount: 0,
  categoryId: null,
  topic: null,
  icon: null,
  pinnedCount: 0,
  removedMemberMayRead: false,
};

function participant(
  accountId: string,
  sinceMs: number,
  overrides: Partial<ScopedVoiceParticipant> = {},
): ScopedVoiceParticipant {
  return { video: false,
    accountId,
    displayName: null,
    deviceId: `${accountId.slice(0, 1)}-device`,
    muted: false,
    deafened: false,
    sinceMs,
    isLocal: false,
    link: { state: "connected", path: "direct", initiator: true },
    blocked: false,
    ...overrides,
  };
}

const connectedLink = (path: "direct" | "relayed"): ScopedVoiceLink => ({
  state: "connected",
  path,
  initiator: false,
});

const NAMES: Record<string, string> = {
  [LOCAL_ACCOUNT_ID]: "You",
  [FRIEND_ACCOUNT_ID]: "Mert",
  [RELAYED_ACCOUNT_ID]: "Lena",
  [RETRYING_ACCOUNT_ID]: "Aiko",
};

function render({
  participants = [],
  connected = false,
  joining = false,
  busy = false,
  speaking = new Set<string>(),
  live = new Set<string>(),
  active = false,
  unreadCount = 0,
  menuEntries = [],
  channel = lounge,
  locale = "en",
}: {
  participants?: ScopedVoiceParticipant[];
  connected?: boolean;
  joining?: boolean;
  busy?: boolean;
  speaking?: ReadonlySet<string>;
  live?: ReadonlySet<string>;
  active?: boolean;
  unreadCount?: number;
  menuEntries?: readonly HubMenuEntry[];
  channel?: ScopedChannelSummary;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceChannelItem
        channel={channel}
        participants={participants}
        connected={connected}
        joining={joining}
        busy={busy}
        speaking={speaking}
        live={live}
        onWatch={() => {}}
        participantName={(item) => NAMES[item.accountId] ?? item.accountId.slice(0, 12)}
        onJoin={() => {}}
        onOpenStage={() => {}}
        active={active}
        unreadCount={unreadCount}
        menuEntries={menuEntries}
      />
    </I18nProvider>,
  );
}

const everyone = [
  participant(FRIEND_ACCOUNT_ID, 20, { muted: true }),
  participant(LOCAL_ACCOUNT_ID, 30, { isLocal: true, link: null }),
  participant(RELAYED_ACCOUNT_ID, 10, { deafened: true, link: connectedLink("relayed") }),
  participant(RETRYING_ACCOUNT_ID, 40, { link: { state: "retrying", reason: "failed" } }),
];

describe("ScopedVoiceChannelItem", () => {
  it("is a join button named for the channel, with its participant count and a Join hint", () => {
    const html = render({ participants: [participant(FRIEND_ACCOUNT_ID, 1)] });
    const row = byRole(html, "button", "Join voice channel lounge");
    expect(row).not.toBeNull();
    expect(row?.attrs["data-connected"]).toBe("false");
    expect(row?.attrs["aria-current"]).toBeUndefined();
    expect(hasPart(html, "voice-channel", "join-hint")).toBe(true);
    expect(html).toMatch(/data-part="count"[^>]*><span>1</);
  });

  it("names the connected channel, shows how long it has been live, and drops the Join hint", () => {
    const html = render({
      connected: true,
      active: true,
      participants: [participant(LOCAL_ACCOUNT_ID, Date.now() - 65_000, { isLocal: true })],
    });
    const row = byRole(html, "button", "Voice channel lounge, connected");
    expect(row?.attrs["data-connected"]).toBe("true");
    expect(row?.attrs["aria-current"]).toBe("page");
    expect(hasPart(html, "voice-channel", "join-hint")).toBe(false);
    expect(hasPart(html, "voice-channel", "live")).toBe(true);
  });

  it("marks a join in flight busy and waits while another voice command runs", () => {
    const joining = byRole(render({ joining: true }), "button", "Joining voice channel lounge\u2026");
    expect(joining?.attrs["aria-busy"]).toBe("true");
    // Waiting keeps the row focusable: aria-disabled, never the native attribute.
    const waiting = byRole(render({ busy: true }), "button", "Join voice channel lounge");
    expect(waiting?.attrs["aria-disabled"]).toBe("true");
    expect(waiting !== null && "disabled" in waiting.attrs).toBe(false);
    const connected = byRole(
      render({ busy: true, connected: true }),
      "button",
      "Voice channel lounge, connected",
    );
    expect(connected?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("lists the participants in join order, this device included, as every concept draws them", () => {
    const html = render({ participants: everyone, connected: true });
    const list = byRole(html, "list", "In lounge");
    expect(list).not.toBeNull();
    const names = [...html.matchAll(/<span(?=[^>]*data-scope="voice-participant")(?=[^>]*data-part="name")[^>]*><span[^>]*>([^<]+)<\/span>/g)].map(
      (match) => match[1],
    );
    expect(names).toEqual(["Lena", "Mert", "You", "Aiko"]);
    expect(countRole(html, "listitem")).toBe(4);
    expect(html).not.toContain("(you)");
  });

  // Test round 1, T12: right-click (or the Menu key) on a participant opens the person's menu.
  it("makes every participant but this device a stop of the keyboard for the person's menu", () => {
    const html = render({ participants: everyone, connected: true });
    const rows = [...html.matchAll(/<li[^>]*data-scope="voice-participant"[^>]*>/g)].map(
      (match) => match[0],
    );
    expect(rows).toHaveLength(4);
    const local = rows.filter((row) => row.includes("data-local"));
    expect(local).toHaveLength(1);
    expect(local[0]).not.toContain("tabindex");
    for (const row of rows.filter((entry) => !entry.includes("data-local"))) {
      expect(row).toContain('tabindex="0"');
    }
  });

  it("gives a participant no menu of its own while nobody is in the channel", () => {
    expect(render({ participants: [] })).not.toContain("voice-participant");
  });

  it("says who speaks, the flags and a retrying link's pending state, and nothing of a relayed link", () => {
    const html = render({
      participants: everyone,
      connected: true,
      speaking: new Set([scopedVoiceDeviceKey(LOCAL_ACCOUNT_ID, "4-device")]),
    });
    expect(html).toContain("Speaking");
    expect(byRole(html, "img", "Muted")).not.toBeNull();
    expect(byRole(html, "img", "Deafened")).not.toBeNull();
    expect(html).not.toContain("relay");
    expect(html).toContain("Reconnecting\u2026");
  });

  it("offers the list's entries in the row's actions menu, never a floating gear", () => {
    const plain = byRole(render(), "button", "Join voice channel lounge");
    expect(plain?.attrs["aria-haspopup"]).toBeUndefined();
    const managed = render({
      menuEntries: [
        { id: "edit", label: "Edit channel…", onSelect: () => {} },
        { id: "settings", label: "Channel settings", onSelect: () => {} },
      ],
    });
    expect(byRole(managed, "button", "Join voice channel lounge")?.attrs["aria-haspopup"]).toBe("menu");
    expect(byRole(managed, "button", "Channel settings")).toBeNull();
    expect(byRole(managed, "button", "Edit channel…")).toBeNull();
  });

  // Test round 1, T40: a voice channel that holds unread messages draws the same circle.
  it("draws the unread circle at the row's end, and none for zero", () => {
    expect(hasPart(render(), "unread-count", "root")).toBe(false);
    const html = render({ unreadCount: 7 });
    expect(hasPart(html, "unread-count", "root")).toBe(true);
    expect(html).toContain("7 unread");
  });

  // T13 (screen sharing): a participant that shares wears the LIVE badge, one click to watch.
  describe("a participant that shares their screen", () => {
    const keyOf = (accountId: string) => scopedVoiceDeviceKey(accountId, `${accountId[0]}-device`);
    const friendKey = keyOf(FRIEND_ACCOUNT_ID);
    const localKey = keyOf(LOCAL_ACCOUNT_ID);
    const plain = render({ participants: everyone, connected: true });

    it("wears the LIVE badge, one button to watch named for the person", () => {
      const html = render({ participants: everyone, connected: true, live: new Set([friendKey]) });
      const badge = byRole(html, "button", "Watch Mert's screen");
      expect(badge).not.toBeNull();
      expect(badge?.attrs["data-compact"]).toBe("");
      expect(hasPart(html, "live-badge", "label")).toBe(false);
      expect(byRole(html, "button", "Watch Lena's screen")).toBeNull();
      expect(countRole(html, "button")).toBe(countRole(plain, "button") + 1);
    });

    it("has no badge for the others, and none when nobody shares", () => {
      expect(hasPart(plain, "live-badge", "root")).toBe(false);
    });

    it("shows this device's own share as a sign, never a button to watch it", () => {
      const html = render({ participants: everyone, connected: true, live: new Set([localKey]) });
      expect(byRole(html, "img", "You're sharing")).not.toBeNull();
      expect(byRole(html, "button", "Watch You's screen")).toBeNull();
    });

    it("shows a blocked person's share as a sign with no Watch", () => {
      const blocked = participant(FRIEND_ACCOUNT_ID, 20, { blocked: true });
      const html = render({ participants: [blocked], connected: true, live: new Set([friendKey]) });
      expect(byRole(html, "img", "Mert is live")).not.toBeNull();
      expect(byRole(html, "button", "Watch Mert's screen")).toBeNull();
    });

    it("is written in Turkish when the app is", () => {
      const html = render({
        participants: everyone,
        connected: true,
        live: new Set([friendKey]),
        locale: "tr",
      });
      expect(byRole(html, "button", "Mert ki\u015fisinin ekran\u0131n\u0131 izle")).not.toBeNull();
    });
  });

  it("shows a lock on a private channel and localizes the row", () => {
    const html = render({ channel: { ...lounge, isPrivate: true }, locale: "tr" });
    expect(hasPart(html, "voice-channel", "lock")).toBe(true);
    expect(byRole(html, "button", "lounge ses kanal\u0131na kat\u0131l")).not.toBeNull();
  });

  describe("participant state icons", () => {
    it("maps the voice state to icons in order, none when nothing is on", () => {
      expect(voiceParticipantFlags({ video: false, muted: false, deafened: false })).toEqual([]);
      expect(voiceParticipantFlags({ video: true, muted: true, deafened: true })).toEqual([
        "camera",
        "muted",
        "deafened",
      ]);
    });

    it("shows the camera icon, with its label, on a member whose camera is on", () => {
      const html = render({
        participants: [
          participant(LOCAL_ACCOUNT_ID, 10, { isLocal: true, video: true }),
          participant(FRIEND_ACCOUNT_ID, 20),
        ],
        connected: true,
      });
      expect(html.match(/data-flag="camera"/g)?.length).toBe(1);
      expect(html).toContain('aria-label="Camera on"');
    });

    it("says the camera in Turkish and shows none when the camera is off", () => {
      const on = render({
        participants: [participant(FRIEND_ACCOUNT_ID, 20, { video: true })],
        locale: "tr",
      });
      expect(on).toContain('aria-label="Kamera açık"');
      const off = render({ participants: [participant(FRIEND_ACCOUNT_ID, 20)] });
      expect(off).not.toContain('data-flag="camera"');
    });
  });
});
