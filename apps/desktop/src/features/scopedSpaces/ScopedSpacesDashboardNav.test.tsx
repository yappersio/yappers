import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedDashboardChannel, ScopedDashboardParticipant } from "../../bridge/scopedSpacesDashboardBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { ScopedSpacesDashboardNav, type ScopedDashboardVoiceActions } from "./ScopedSpacesDashboardNav";
import { sortScopedDashboardSpaces, type ScopedDashboardSort, type ScopedDashboardSpace } from "./scopedSpacesDashboardModel";

const ACCOUNT_ID = "f".repeat(64);
const NEW_SPACE = "a".repeat(64);
const OLD_SPACE = "b".repeat(64);
const EPOCH_SPACE = "c".repeat(64);
const UNKNOWN_SPACE = "d".repeat(64);
const GENERAL = "1".repeat(64);
const ANNOUNCEMENTS = "2".repeat(64);
const LOUNGE = "3".repeat(64);
const LOBBY = "4".repeat(64);
const SILENT = "5".repeat(64);

function participant(index: number): ScopedDashboardParticipant {
  return { accountId: String(index).repeat(64), displayName: `Person ${index}`, blocked: index === 1, muted: false, deafened: false };
}

function channel(channelId: string, name: string, overrides: Partial<ScopedDashboardChannel> = {}): ScopedDashboardChannel {
  return { channelId, name, icon: null, isPrivate: false, mode: "read_write", channelType: "text",
    unreadCount: 0, mentionCount: 0, mentionsPartial: false, lastActivityMs: null, participants: [], ...overrides };
}

function space(spaceId: string, name: string, overrides: Partial<ScopedDashboardSpace> = {}): ScopedDashboardSpace {
  return { spaceId, name, ownerAccountId: null, isOwner: false, isMember: true, permissions: [], isAdmin: false,
    channelCount: 0, avatar: null, archived: false, memberCount: 0, onlineCount: null, unreadCount: 0,
    mentionCount: 0, mentionsPartial: false, lastActivityMs: null, channels: [], ...overrides };
}

const SPACES: readonly ScopedDashboardSpace[] = [
  space(OLD_SPACE, "Alpha", { lastActivityMs: 10, onlineCount: 0, memberCount: 7, unreadCount: 100, mentionCount: 2,
    channels: [
      channel(ANNOUNCEMENTS, "announcements", { unreadCount: 100, mentionCount: 2, lastActivityMs: 10, isPrivate: true, mode: "read_only" }),
      channel(LOBBY, "Lobby", { channelType: "voice", participants: Array.from({ length: 7 }, (_, index) => participant(index + 1)) }),
      channel(SILENT, "Silent", { channelType: "voice" }),
    ] }),
  space(NEW_SPACE, "Zebra", { lastActivityMs: 40, memberCount: 2, unreadCount: 3,
    channels: [channel(GENERAL, "general", { unreadCount: 3, lastActivityMs: 40 }),
      channel(LOUNGE, "Lounge", { channelType: "voice", participants: [participant(8), participant(9)] })] }),
  space(UNKNOWN_SPACE, "Cedar", { memberCount: null, unreadCount: null, mentionCount: null, mentionsPartial: null, channels: null }),
  space(EPOCH_SPACE, "Birch", { lastActivityMs: 0, onlineCount: 1, memberCount: 1 }),
];

const IDLE_VOICE: ScopedDashboardVoiceActions = {
  connected: null, joiningChannelId: null, busy: false, onJoin: () => {},
};

function render(spaces: readonly ScopedDashboardSpace[] = SPACES, locale: "en" | "tr" = "en",
  voice: ScopedDashboardVoiceActions = IDLE_VOICE): string {
  return renderToStaticMarkup(<MemoryRouter initialEntries={["/spaces"]}>
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedSpacesDashboardNav accountId={ACCOUNT_ID} spaces={spaces} voice={voice} />
    </I18nProvider>
  </MemoryRouter>);
}

function descendants(node: MarkupNode, matches: (node: MarkupNode) => boolean): MarkupNode[] {
  return [...(matches(node) ? [node] : []), ...node.children.flatMap((child) => descendants(child, matches))];
}

function parts(node: MarkupNode, scope: string, part: string): MarkupNode[] {
  return descendants(node, (candidate) => candidate.attrs["data-scope"] === scope && candidate.attrs["data-part"] === part);
}

function list(html: string, name: string): MarkupNode {
  const node = byRole(html, "list", name);
  expect(node, name).not.toBeNull();
  return node as MarkupNode;
}

describe("ScopedSpacesDashboardNav: Space navigation", () => {
  it.each<ScopedDashboardSort>(["activity", "name", "unread", "dock"])(
    "keeps latest activity order when the main grid has been sorted by %s",
    (sort) => {
      const grid = sortScopedDashboardSpaces(SPACES, sort, [UNKNOWN_SPACE, EPOCH_SPACE, OLD_SPACE, NEW_SPACE]);
      const links = parts(list(render(grid), "Spaces by latest activity"), "spaces-dashboard-nav", "space-link");
      expect(links.map((link) => link.attrs.href)).toEqual([
        `/spaces/${NEW_SPACE}`, `/spaces/${OLD_SPACE}`, `/spaces/${EPOCH_SPACE}`, `/spaces/${UNKNOWN_SPACE}`,
      ]);
      expect(links.map((link) => textContent(parts(link, "list-row", "label")[0]))).toEqual(["Zebra", "Alpha", "Birch", "Cedar"]);
    },
  );

  it("shows unknown online counts separately from a confirmed zero and preserves unread ceilings and mentions", () => {
    const links = parts(list(render(), "Spaces by latest activity"), "spaces-dashboard-nav", "space-link");
    const newest = links.find((link) => link.attrs.href === `/spaces/${NEW_SPACE}`) as MarkupNode;
    const oldest = links.find((link) => link.attrs.href === `/spaces/${OLD_SPACE}`) as MarkupNode;
    expect(textContent(parts(newest, "list-row", "meta")[0])).toBe("Online count unavailable");
    expect(textContent(parts(oldest, "list-row", "meta")[0])).toBe("0 online");
    expect(textContent(oldest)).toContain("100+ unread");
    expect(textContent(oldest)).toContain("@2");
    expect(textContent(oldest)).toContain("2 mentions");
    const unknown = links.find((link) => link.attrs.href === `/spaces/${UNKNOWN_SPACE}`) as MarkupNode;
    expect(textContent(unknown)).not.toContain("unread");
    expect(textContent(unknown)).not.toContain("mentions");
  });
});

describe("ScopedSpacesDashboardNav: cross-Space attention and voice", () => {
  it("links unread and mentioned channels from both Spaces with the channel, Space and counts in each accessible name", () => {
    const html = render();
    const links = parts(list(html, "Unread and mentions"), "spaces-dashboard", "channel-link");
    expect(links.map((link) => link.attrs.href)).toEqual([
      `/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`, `/spaces/${NEW_SPACE}/channels/${GENERAL}`,
    ]);
    expect(byRole(html, "link", "announcements in Alpha, 100+ unread, 2 mentions")?.attrs.href)
      .toBe(`/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`);
    expect(byRole(html, "link", "general in Zebra, 3 unread")?.attrs.href)
      .toBe(`/spaces/${NEW_SPACE}/channels/${GENERAL}`);
    expect(parts(links[0], "spaces-dashboard", "private")).toHaveLength(1);
    expect(parts(links[1], "spaces-dashboard", "private")).toHaveLength(0);
  });

  it("offers occupied voice channels across Spaces and counts the complete participant lists", () => {
    const html = render();
    const voice = list(html, "Live voice");
    const buttons = descendants(voice, (node) => node.attrs["data-scope"] === "button" && node.attrs["data-part"] === "root");
    expect(buttons.map((button) => button.attrs["aria-label"])).toEqual([
      "Join voice channel Lobby in Alpha", "Join voice channel Lounge in Zebra",
    ]);
    expect(buttons.map((button) => textContent(descendants(button, (node) => "data-numeric" in node.attrs)[0]))).toEqual(["7", "2"]);
    expect(byRole(html, "button", "Join voice channel Lobby in Alpha")?.attrs["aria-disabled"]).toBeUndefined();
    expect(textContent(voice)).not.toContain("Silent");
  });

  it("keeps a connected channel available while a different join is pending and never labels the pending one connected", () => {
    const html = render(SPACES, "en", { connected: { spaceId: OLD_SPACE, channelId: LOBBY },
      joiningChannelId: LOUNGE, busy: true, onJoin: () => {} });
    const connected = byRole(html, "button", "Voice channel Lobby, connected");
    const joining = byRole(html, "button", "Join voice channel Lounge in Zebra");
    expect(connected).not.toBeNull();
    expect(connected?.attrs["aria-disabled"]).toBeUndefined();
    expect(connected?.attrs["aria-busy"]).toBeUndefined();
    expect(joining?.attrs["aria-disabled"]).toBe("true");
    expect(joining?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Voice channel Lounge, connected")).toBeNull();
  });

  it("blocks other voice joins during a pending operation without claiming they are already joining", () => {
    const html = render(SPACES, "en", { ...IDLE_VOICE, busy: true, joiningChannelId: null });
    const buttons = descendants(list(html, "Live voice"), (node) => node.attrs["data-scope"] === "button" && node.attrs["data-part"] === "root");
    expect(buttons.map((button) => button.attrs["aria-disabled"])).toEqual(["true", "true"]);
    expect(buttons.map((button) => button.attrs["aria-busy"])).toEqual([undefined, undefined]);
  });
});

describe("ScopedSpacesDashboardNav: truth and localization", () => {
  it.each([
    { locale: "en" as const, listTitle: "Unread and mentions", spaceListTitle: "Spaces by latest activity", noUnread: "You're up to date.",
      accessibleName: "announcements in Alpha, Some mentions may be missing.", explanation: "Some mentions may be missing." },
    { locale: "tr" as const, listTitle: "Okunmayanlar ve bahsetmeler", spaceListTitle: "Son etkinliğe göre Space'ler", noUnread: "Tüm mesajları okudun.",
      accessibleName: "Alpha içindeki announcements, Bazı bahsetmeler görünmeyebilir.", explanation: "Bazı bahsetmeler görünmeyebilir." },
  ])("$locale keeps a zero-hit partial mention scan visible as unknown attention", ({ locale, listTitle, spaceListTitle, noUnread, accessibleName, explanation }) => {
    const pending = space(OLD_SPACE, "Alpha", { mentionsPartial: true,
      channels: [channel(ANNOUNCEMENTS, "announcements", { mentionsPartial: true })] });
    const html = render([pending], locale);
    const channelLinks = parts(list(html, listTitle), "spaces-dashboard", "channel-link");
    expect(channelLinks.map((link) => link.attrs.href)).toEqual([`/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`]);
    expect(byRole(html, "link", accessibleName)?.attrs.href).toBe(`/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`);
    expect(parts(channelLinks[0], "badge", "label").map(textContent)).toEqual(["@?"]);
    expect(parts(list(html, spaceListTitle), "badge", "label").map(textContent)).toEqual(["@?"]);
    expect(textContent(list(html, spaceListTitle))).toContain(explanation);
    expect(textContent(parseMarkup(html))).not.toContain(noUnread);
  });

  it.each([
    { locale: "en" as const, listTitle: "Unread and mentions", spaceListTitle: "Spaces by latest activity", atLeast: "At least 2 mentions",
      accessibleName: "announcements in Alpha, 3 unread, At least 2 mentions, Some mentions may be missing." },
    { locale: "tr" as const, listTitle: "Okunmayanlar ve bahsetmeler", spaceListTitle: "Son etkinliğe göre Space'ler", atLeast: "En az 2 bahsetme",
      accessibleName: "Alpha içindeki announcements, 3 okunmadı, En az 2 bahsetme, Bazı bahsetmeler görünmeyebilir." },
  ])("$locale marks known hits from a partial scan as a lower bound on Space and channel badges", ({ locale, listTitle, spaceListTitle, atLeast, accessibleName }) => {
    const partial = space(OLD_SPACE, "Alpha", { unreadCount: 3, mentionCount: 2, mentionsPartial: true,
      channels: [channel(ANNOUNCEMENTS, "announcements", { unreadCount: 3, mentionCount: 2, mentionsPartial: true })] });
    const html = render([partial], locale);
    const channelLinks = parts(list(html, listTitle), "spaces-dashboard", "channel-link");
    expect(byRole(html, "link", accessibleName)?.attrs.href).toBe(`/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`);
    expect(parts(channelLinks[0], "badge", "label").map(textContent)).toEqual(["3", "@2+"]);
    expect(parts(list(html, spaceListTitle), "badge", "label").map(textContent)).toEqual(["3", "@2+"]);
    expect(textContent(list(html, spaceListTitle))).toContain(atLeast);
  });

  it.each([
    { locale: "en" as const, spacesTitle: "Spaces by latest activity", unreadTitle: "Unread and mentions", voiceTitle: "Live voice",
      loading: "Loading Space activity…", noUnread: "You're up to date.", noVoice: "No live voice channels." },
    { locale: "tr" as const, spacesTitle: "Son etkinliğe göre Space'ler", unreadTitle: "Okunmayanlar ve bahsetmeler", voiceTitle: "Canlı ses",
      loading: "Space etkinlikleri yükleniyor…", noUnread: "Tüm mesajları okudun.", noVoice: "Canlı ses kanalı yok." },
  ])("$locale loading waits for all missing facts before making empty-state claims", ({ locale, spacesTitle, unreadTitle, voiceTitle, loading, noUnread, noVoice }) => {
    const missing = space(UNKNOWN_SPACE, "Waiting", { memberCount: null, unreadCount: null, mentionCount: null, mentionsPartial: null, channels: null });
    const words = textContent(parseMarkup(render([space(OLD_SPACE, "Known empty"), missing], locale)));
    expect(words.split(loading)).toHaveLength(3);
    expect(words).not.toContain(noUnread);
    expect(words).not.toContain(noVoice);
    const html = render([space(OLD_SPACE, "Known empty")], locale);
    expect(byRole(html, "heading", spacesTitle)).not.toBeNull();
    expect(byRole(html, "heading", unreadTitle)).not.toBeNull();
    expect(byRole(html, "heading", voiceTitle)).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain(noUnread);
    expect(textContent(parseMarkup(html))).toContain(noVoice);
    expect(textContent(parseMarkup(html))).not.toContain(loading);
  });

  it("keeps known unread and live voice rows visible while another Space's facts are still missing", () => {
    const html = render();
    expect(byRole(html, "link", "general in Zebra, 3 unread")).not.toBeNull();
    expect(byRole(html, "button", "Join voice channel Lobby in Alpha")).not.toBeNull();
    const words = textContent(parseMarkup(html));
    expect(words).not.toContain("You're up to date.");
    expect(words).not.toContain("No live voice channels.");
  });

  it("speaks Turkish for counts and actions while preserving the peer's Space and channel names", () => {
    const html = render(SPACES, "tr");
    expect(byRole(html, "list", "Son etkinliğe göre Space'ler")).not.toBeNull();
    expect(byRole(html, "list", "Okunmayanlar ve bahsetmeler")).not.toBeNull();
    expect(byRole(html, "list", "Canlı ses")).not.toBeNull();
    expect(byRole(html, "link", "Alpha içindeki announcements, 100+ okunmadı, 2 bahsetme")?.attrs.href)
      .toBe(`/spaces/${OLD_SPACE}/channels/${ANNOUNCEMENTS}`);
    expect(byRole(html, "button", "Alpha içindeki Lobby ses kanalına katıl")).not.toBeNull();
    const words = textContent(parseMarkup(html));
    expect(words).toContain("0 çevrimiçi");
    expect(words).toContain("Çevrimiçi sayısı bilinmiyor");
    expect(words).toContain("@2");
  });
});
