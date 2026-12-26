import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedDashboardChannel } from "../../bridge/scopedSpacesDashboardBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { joinScopedDashboardVoice, ScopedSpacesDashboard, type ScopedSpacesDashboardProps } from "./ScopedSpacesDashboard";
import type { ScopedDashboardSpace } from "./scopedSpacesDashboardModel";
import { useSpaceImage } from "./spaceImages";
import { joinScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceStore } from "./scopedVoiceStore";

vi.mock("./spaceImages", () => ({ useSpaceImage: vi.fn(() => ({ url: null })) }));
vi.mock("./scopedVoiceActions", async (original) => ({
  ...(await original<typeof import("./scopedVoiceActions")>()), joinScopedVoiceChannel: vi.fn(async () => {}),
}));

const ACCOUNT = "a".repeat(64);
const SPACE = "b".repeat(64);
const SECOND = "c".repeat(64);
const GENERAL = "d".repeat(64);
const VOICE = "e".repeat(64);
const PERSON = "f".repeat(64);
const AVATAR = { operationId: "1".repeat(64), mediaType: "image/png", pixelWidth: 32, pixelHeight: 32,
  encodedBytes: 256, available: false };

function channel(id: string, name: string, overrides: Partial<ScopedDashboardChannel> = {}): ScopedDashboardChannel {
  return { channelId: id, name, icon: null, isPrivate: false, mode: "read_write", channelType: "text",
    unreadCount: 0, mentionCount: 0, mentionsPartial: false, lastActivityMs: null, participants: [], ...overrides };
}
function space(id = SPACE, overrides: Partial<ScopedDashboardSpace> = {}): ScopedDashboardSpace {
  return { spaceId: id, name: "Zebra Crew", ownerAccountId: null, isOwner: false, isMember: true,
    permissions: [], isAdmin: false, channelCount: 2, avatar: AVATAR, archived: false,
    keysNeedUpdate: false,
    memberCount: 8, onlineCount: 0, unreadCount: 143, mentionCount: 2, mentionsPartial: false, lastActivityMs: 2000,
    channels: [channel(GENERAL, "general", { lastActivityMs: 2000, unreadCount: 100, mentionCount: 2 }),
      channel(VOICE, "Lounge", { channelType: "voice", participants: [
        { accountId: PERSON, displayName: "Aiko", blocked: true, muted: true, deafened: false },
      ] })], ...overrides };
}
function voice(channelSpace = SPACE, channelId = VOICE): ScopedVoiceState {
  return { channel: { joinId: "1".repeat(32), video: false, canShare: true, spaceId: channelSpace,
    channelId, muted: false, deafened: false }, mediaActive: false,
    mediaError: null, deviceState: null, pushToTalk: false, transmitHeld: false, inputDeviceId: null, outputDeviceId: null,
    aiNoiseSuppression: true, inputSensitivity: 50, systemEcho: null,
    call: { forwarded: false, relayingFor: 0, notice: null } };
}
function render(overrides: Partial<ScopedSpacesDashboardProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(<MemoryRouter initialEntries={["/spaces"]}>
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedSpacesDashboard accountId={ACCOUNT} spaces={[space(), space(SECOND, { name: "Alpha Crew", lastActivityMs: 1000, avatar: null })]}
        contacts={[]} localName={null} loading={false} errorCode={null} onRetry={() => {}}
        onCreate={() => {}} onJoin={() => {}} {...overrides} />
    </I18nProvider>
  </MemoryRouter>);
}
function parts(html: string, part: string): MarkupNode[] {
  const visit = (node: MarkupNode): MarkupNode[] => [
    ...(node.attrs["data-scope"] === "spaces-dashboard" && node.attrs["data-part"] === part ? [node] : []),
    ...node.children.flatMap(visit),
  ];
  return visit(parseMarkup(html));
}
function findPart(node: MarkupNode, part: string): MarkupNode | null {
  if (node.attrs["data-scope"] === "spaces-dashboard" && node.attrs["data-part"] === part) return node;
  for (const child of node.children) {
    const found = findPart(child, part);
    if (found !== null) return found;
  }
  return null;
}

beforeEach(() => {
  vi.mocked(useSpaceImage).mockClear();
  vi.mocked(joinScopedVoiceChannel).mockReset().mockResolvedValue(undefined);
  scopedVoiceStore.setState({ accountId: ACCOUNT, voice: null, pending: null, errorCode: null });
});

describe("ScopedSpacesDashboard directory overflow", () => {
  it("shows a banner for Spaces the full directory cannot list", () => {
    const html = render({ directoryOverflow: 3 });
    expect(html).toContain("3 Spaces are not listed");
  });
});

describe("ScopedSpacesDashboard", () => {
  it("uses the existing named sort control, first column, width-filling card list and Create/Join actions", () => {
    const html = render();
    expect(byRole(html, "combobox", "Sort Spaces")).not.toBeNull();
    // The value says what it sorts by: the caption is the select's name only, never shown (decision 2026-10-03).
    expect(html).toMatch(/data-scope="select" data-part="label"[^>]*data-visibility="hidden"[^>]*>Sort Spaces</);
    expect(byRole(html, "list", "Spaces by latest activity")).not.toBeNull();
    expect(byRole(html, "list", "Spaces")).not.toBeNull();
    expect(parts(html, "card").map((card) => card.attrs["data-space-id"])).toEqual([SPACE, SECOND]);
    // Create and Join are compact header actions, never cards of their own (#22).
    expect(parts(html, "action-card")).toHaveLength(0);
    expect(byRole(html, "button", "Create Space")).not.toBeNull();
    expect(byRole(html, "button", "Join a Space")).not.toBeNull();
  });

  it("shows truthful counts, capped unread badges, activity, real channel links and named voice participants", () => {
    const html = render();
    const card = textContent(parts(html, "card")[0]);
    expect(card).toContain("8 members");
    expect(card).toContain("0 online");
    expect(card).toContain("100+ unread");
    expect(card).not.toContain("143 unread");
    expect(card).toContain("Last activity");
    expect(card).toContain("Aiko");
    expect(card).toContain("Blocked");
    expect(card).toContain("Muted");
    expect(byRole(html, "link", "general in Zebra Crew, 100+ unread, 2 mentions")?.attrs.href)
      .toBe(`/spaces/${SPACE}/channels/${GENERAL}`);
    expect(byRole(html, "button", "Join voice channel Lounge")).not.toBeNull();
  });

  it("mounts unavailable Space avatars through the shared image loader so they can fetch and retry", () => {
    render();
    expect(vi.mocked(useSpaceImage).mock.calls.filter(([id]) => id === SPACE).map(([, avatar]) => avatar))
      .toEqual([AVATAR, AVATAR]);
  });

  it("keeps each tile's facts on its bottom edge, after the body and outside it", () => {
    for (const card of parts(render(), "card")) {
      const body = findPart(card, "body");
      const facts = findPart(card, "facts");
      expect(body).not.toBeNull();
      expect(facts).not.toBeNull();
      // Not nested in the body: the card's free space grows above the footer, never under it (#55).
      expect(facts!.parent).toBe(body!.parent);
      expect(facts!.parent!.children.indexOf(facts!)).toBe(body!.parent!.children.indexOf(body!) + 1);
      expect(facts!.tag).toBe("footer");
      expect(textContent(facts!)).toContain("8 members");
    }
  });

  it("keeps base cards and unknown facts while the summary loads, without claiming all channels are read", () => {
    const html = render({ loading: true, spaces: [space(SPACE, { channels: null, memberCount: null,
      onlineCount: null, unreadCount: null, mentionCount: null, mentionsPartial: null, lastActivityMs: null })] });
    expect(parts(html, "card")).toHaveLength(1);
    expect(html).toContain("Loading Space activity");
    expect(html).toContain("Online count unavailable");
    expect(html).not.toContain("You&#x27;re up to date");
    expect(textContent(parts(html, "card")[0])).not.toContain("0 members");
    expect(textContent(parts(html, "card")[0])).not.toContain("No recent activity available");
  });

  it("retains known activity with Retry after a failed refresh and keeps deleted/non-member Spaces out", () => {
    const html = render({ errorCode: "state_unavailable", spaces: [space(),
      space(SECOND, { archived: true }), space("2".repeat(64), { isMember: false })] });
    expect(parts(html, "card")).toHaveLength(1);
    expect(html).toContain("Space activity couldn&#x27;t be refreshed");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(textContent(parts(html, "card")[0])).toContain("8 members");
  });

  it("does not keep claiming a first failed summary is loading or complete in its Nav and cards", () => {
    const html = render({ loading: false, errorCode: "state_unavailable", spaces: [space(SPACE, {
      channels: null, memberCount: null, onlineCount: null, unreadCount: null, mentionCount: null,
      mentionsPartial: null, lastActivityMs: null,
    })] });
    expect(html).toContain("Not available yet");
    expect(html).not.toContain("Loading Space activity");
    expect(html).not.toContain("You&#x27;re up to date");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });

  it("shows no mention badge without a confirmed hit and describes known partial hits as a lower bound", () => {
    for (const count of [0, 3]) {
      const html = render({ spaces: [space(SPACE, { mentionCount: count, mentionsPartial: true,
        channels: [channel(GENERAL, "general", { unreadCount: 100, mentionCount: count, mentionsPartial: true })] })] });
      expect(textContent(parts(html, "card")[0])).not.toContain("@?");
      if (count > 0) expect(textContent(parts(html, "card")[0])).toContain("@3+");
      expect(html).toContain("Some mentions may be missing.");
      expect(byRole(html, "list", "Unread and mentions")).not.toBeNull();
      if (count > 0) expect(html).toContain("At least 3 mentions");
      else expect(html).not.toContain("At least");
    }
  });

  it("sorts the main cards by name while Nav continues to show latest activity", () => {
    const html = render({ initialSort: "name" });
    expect(parts(html, "card").map((card) => card.attrs["data-space-id"])).toEqual([SECOND, SPACE]);
    expect(textContent(byRole(html, "list", "Spaces by latest activity")!)).toMatch(/Zebra Crew.*Alpha Crew/s);
  });

  it("speaks Turkish for the dashboard, sorting, counts, retry and Create/Join without translating peer names", () => {
    const html = render({ errorCode: "state_unavailable" }, "tr");
    expect(byRole(html, "combobox", "Space'leri sırala")).not.toBeNull();
    expect(byRole(html, "button", "Space oluştur")).not.toBeNull();
    expect(byRole(html, "button", "Bir Space'e katıl")).not.toBeNull();
    expect(html).toContain("Space etkinliği yenilenemedi.");
    expect(html).toContain("8 üye");
    expect(html).toContain("Zebra Crew");
  });
});

describe("dashboard voice join ownership", () => {
  it("opens the requested room only after the guarded voice action actually joined it", async () => {
    const open = vi.fn();
    vi.mocked(joinScopedVoiceChannel).mockImplementation(async () => { scopedVoiceStore.setState({ voice: voice() }); });
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => true, open);
    expect(joinScopedVoiceChannel).toHaveBeenCalledOnce();
    expect(open).toHaveBeenCalledOnce();
  });

  it("stays on the dashboard when a conflict was declined or the native join failed", async () => {
    const open = vi.fn();
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => true, open);
    expect(open).not.toHaveBeenCalled();
    scopedVoiceStore.setState({ errorCode: "scoped_voice_permission_denied" });
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => true, open);
    expect(open).not.toHaveBeenCalled();
  });

  it("does not start another join while busy, with a stale account, or after the target disappeared", async () => {
    const open = vi.fn();
    scopedVoiceStore.setState({ pending: "join" });
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => true, open);
    scopedVoiceStore.setState({ pending: null, accountId: SECOND });
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => true, open);
    scopedVoiceStore.setState({ accountId: ACCOUNT });
    await joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => false, open);
    expect(joinScopedVoiceChannel).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
  });

  it("drops a successful late join after navigation, target removal or an account change", async () => {
    for (const change of ["lifetime", "account"] as const) {
      let current = true;
      let release!: () => void;
      scopedVoiceStore.setState({ accountId: ACCOUNT, voice: null });
      vi.mocked(joinScopedVoiceChannel).mockImplementation(() => new Promise<void>((resolve) => { release = resolve; }));
      const open = vi.fn();
      const pending = joinScopedDashboardVoice(ACCOUNT, SPACE, VOICE, () => current, open);
      scopedVoiceStore.setState({ voice: voice(), ...(change === "account" ? { accountId: SECOND } : {}) });
      if (change === "lifetime") current = false;
      release(); await pending;
      expect(open, change).not.toHaveBeenCalled();
    }
  });
});
