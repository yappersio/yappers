import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SpaceSwitcher as DefaultSwitcher } from "../../app/shell/decor-defaults/SpaceSwitcher";
import type { SwitcherSpaceItem } from "../../app/shell/switcherModel";
import type { SwitcherProps } from "../../app/shell/useSwitcherItem";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { SpaceHeader as NightHeader } from "../../shared/experiences/night/decor/SpaceHeader";
import { SpaceHeader as PixelHeader } from "../../shared/experiences/pixel/decor/SpaceHeader";
import { SpaceHeader as RelayHeader } from "../../shared/experiences/relay/decor/SpaceHeader";
import { SpaceHeader as SkyHeader } from "../../shared/experiences/sky/decor/SpaceHeader";
import { SpaceHeader as LensHeader } from "../../shared/experiences/lens/decor/SpaceHeader";
import { SpaceHeader as HorizonHeader } from "../../shared/experiences/horizon/decor/SpaceHeader";
import { defaultSpacePlace } from "../../state/appearance/spaceArtStore";
import { hasPart } from "../../test/markup";
import { HomeUnreadSpaces } from "../home/HomeUnreadSpaces";
import { SpaceHeaderPhoto } from "./SpaceHeaderPhoto";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { spaceImageLoader } from "./spaceImages";

vi.mock("../../bridge/scopedAvatarBridge", () => ({
  scopedFetchSpaceAvatar: vi.fn(async () => ({ fetched: true })),
  scopedSpaceAvatarImage: vi.fn(async () => ({ image: { mediaType: "image/png", pixelWidth: 8,
    pixelHeight: 8, dataBase64: "AQID" } })),
}));
const { scopedFetchSpaceAvatar, scopedSpaceAvatarImage } = await import("../../bridge/scopedAvatarBridge");

const SPACE = "a".repeat(64), OP = "b".repeat(64);
const avatar = { operationId: OP, mediaType: "image/png", pixelWidth: 8, pixelHeight: 8, encodedBytes: 3, available: false };
const summary = (photo: ScopedSpaceSummary["avatar"]): ScopedSpaceSummary => ({
  spaceId: SPACE, name: "Family", ownerAccountId: null, isOwner: false, isMember: true,
  permissions: [], isAdmin: false, channelCount: 1, avatar: photo, archived: false,
});
function list(photo: ScopedSpaceSummary["avatar"]) {
  scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, { kind: "spaceList", status: "ready",
    spaces: [summary(photo)], syncing: [], requestGeneration: 1, errorCode: null });
}
async function ready() {
  const release = spaceImageLoader.retain(SPACE, OP, { spaceId: SPACE, available: false });
  await vi.advanceTimersByTimeAsync(0);
  return release;
}
function render(element: React.ReactNode) {
  return renderToStaticMarkup(<MemoryRouter><I18nProvider initialPreference="en" systemLanguages={["en"]}>
    {element}
  </I18nProvider></MemoryRouter>);
}

beforeEach(() => {
  vi.useFakeTimers(); spaceImageLoader.clear(); scopedSpaceQueryStore.getState().reset();
  vi.mocked(scopedFetchSpaceAvatar).mockClear();
  vi.mocked(scopedSpaceAvatarImage).mockReset().mockResolvedValue({ image: {
    mediaType: "image/png", pixelWidth: 8, pixelHeight: 8, dataBase64: "AQID" } });
});
afterEach(() => { spaceImageLoader.clear(); vi.useRealTimers(); });

describe("Space header photo", () => {
  it("keeps the scene available until the current photo's browser decode confirms load", async () => {
    list(avatar);
    expect(render(<SpaceHeaderPhoto spaceId={SPACE} />)).not.toContain('data-part="photo"');
    const release = await ready();
    const html = render(<SpaceHeaderPhoto spaceId={SPACE} />);
    expect(html).toContain('data-part="photo"');
    expect(html).toContain('src="blob:');
    expect(html).not.toContain('data-ready=""');
    expect(vi.mocked(scopedFetchSpaceAvatar)).toHaveBeenCalledWith(SPACE);
    release();
  });
  it("removes the overlay immediately when the current avatar is cleared", async () => {
    list(avatar); const release = await ready();
    expect(hasPart(render(<SpaceHeaderPhoto spaceId={SPACE} />), "space-header", "photo")).toBe(true);
    list(null);
    expect(hasPart(render(<SpaceHeaderPhoto spaceId={SPACE} />), "space-header", "photo")).toBe(false);
    release();
  });
  it("does not cover the scene with a retained previous URL while replacement loads or fails", async () => {
    list(avatar); const release = await ready();
    const oldUrl = spaceImageLoader.snapshot(SPACE).url;
    let reject!: (reason?: unknown) => void;
    vi.mocked(scopedSpaceAvatarImage).mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
    const replacement = { ...avatar, operationId: "c".repeat(64), available: true };
    list(replacement);
    const releaseReplacement = spaceImageLoader.retain(SPACE, replacement.operationId, { spaceId: SPACE, available: true });
    expect(spaceImageLoader.snapshot(SPACE).url).toBe(oldUrl);
    expect(hasPart(render(<SpaceHeaderPhoto spaceId={SPACE} />), "space-header", "photo")).toBe(false);
    reject(new Error("photo unavailable")); await vi.advanceTimersByTimeAsync(0);
    expect(spaceImageLoader.snapshot(SPACE).status).toBe("failed");
    expect(hasPart(render(<SpaceHeaderPhoto spaceId={SPACE} />), "space-header", "photo")).toBe(false);
    release(); releaseReplacement();
  });
  it.each([defaultSpacePlace(SPACE), { kind: "artwork", id: "tokyo" } as const])("prioritizes a known photo over generated or chosen art without removing fallback (%o)", async place => {
    list(avatar); const release = await ready();
    const props = { space: { id: SPACE, name: "Family", code: "FA" }, place, status: "ready" as const };
    for (const Header of [NightHeader, PixelHeader, RelayHeader]) {
      const html = render(<Header {...props} />);
      expect(hasPart(html, "space-header", "photo")).toBe(true);
      expect(html).toContain("Family");
    }
    expect(hasPart(render(<NightHeader {...props} />), "space-header", "banner")).toBe(true);
    expect(hasPart(render(<PixelHeader {...props} />), "space-header", "art")).toBe(true);
    expect(hasPart(render(<RelayHeader {...props} />), "relay-place", "art")).toBe(true);
    release();
  });
  it("preserves the three art-free header designs while their existing small photo icons remain", async () => {
    list(avatar); const release = await ready();
    const props = { space: { id: SPACE, name: "Family", code: "FA" }, place: defaultSpacePlace(SPACE), status: "ready" as const };
    for (const Header of [SkyHeader, LensHeader, HorizonHeader]) {
      const html = render(<Header {...props} />);
      expect(hasPart(html, "space-header", "photo")).toBe(false);
      expect(hasPart(html, "space-header", "icon")).toBe(true);
    }
    release();
  });
});

describe("Missing-local photo surfaces", () => {
  const item: SwitcherSpaceItem = { kind: "space", id: `space:${SPACE}`, ref: { kind: "space", spaceId: SPACE },
    pinned: false, folderId: null, docked: false, spaceId: SPACE, name: "Family", place: defaultSpacePlace(SPACE),
    code: "FA", avatar, channelCount: 1, unread: null, attention: null, voiceLive: null,
    refreshing: false, owner: false, syncing: null, canManage: false };
  const noop = () => {};
  const props: SwitcherProps = { accountId: "account", items: [item], currentId: item.id, orientation: "horizontal",
    label: "Spaces", status: "ready", onRetry: noop, onActivate: noop, onPrepare: noop, onContextMenu: noop,
    itemProps: () => ({ ref: noop, tabIndex: 0, "aria-label": "Family", "data-switcher-item": item.id, "data-kind": "space",
      onClick: noop, onKeyDown: noop, onFocus: noop, onContextMenu: noop, onPointerEnter: noop, onPointerLeave: noop,
      onPointerDown: noop, onPointerMove: noop, onPointerUp: noop, onPointerCancel: noop, onLostPointerCapture: noop, onDragStart: noop }) };
  it("mounts the default switcher's shared avatar view despite missing local ciphertext", () => {
    list(avatar);
    const html = render(<DefaultSwitcher {...props} />);
    expect(html).toContain("Family icon");
    expect(html).toContain('data-scope="avatar"');
  });
  it("mounts Home's unread shared avatar view despite missing local ciphertext", () => {
    list(avatar);
    const html = render(<HomeUnreadSpaces accountId="account" rows={[{ spaceId: SPACE, name: "Family", avatar,
      total: 2, saturated: false, channels: [{ channelId: "channel", name: "general", unread: 2 }] }]} />);
    expect(html).toContain("Family icon");
    expect(html).toContain('data-scope="avatar"');
  });
});
