import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import { SpaceHeaderIcon } from "./SpaceHeaderIcon";
import { SpaceImageLayer } from "./SpaceImageLayer";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { spaceImageLoader } from "./spaceImages";

vi.mock("../../bridge/scopedAvatarBridge", () => ({
  scopedFetchSpaceAvatar: vi.fn(async () => ({ fetched: true })),
  scopedSpaceAvatarImage: vi.fn(async () => ({
    image: { mediaType: "image/png", pixelWidth: 8, pixelHeight: 8, dataBase64: "AQID" },
  })),
}));

const { scopedSpaceAvatarImage } = await import("../../bridge/scopedAvatarBridge");

const SPACE_ID = "a".repeat(64);
const OTHER_ID = "b".repeat(64);
const OPERATION = "c".repeat(64);

function summary(spaceId: string, avatar: ScopedSpaceSummary["avatar"]): ScopedSpaceSummary {
  return {
    spaceId,
    name: "Tokyo Crew",
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: [],
    isAdmin: false,
    channelCount: 0,
    avatar,
    archived: false,
    keysNeedUpdate: false,
  };
}

function listSpaces(spaces: ScopedSpaceSummary[]) {
  scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
    kind: "spaceList",
    status: "ready",
    spaces,
    syncing: [],
    requestGeneration: 1,
    errorCode: null,
  });
}

const ICON = { operationId: OPERATION, mediaType: "image/png", pixelWidth: 8, pixelHeight: 8, encodedBytes: 3, available: true };

/** Shows the Space's icon the way a tile does, and lets the loader finish. */
async function showIcon(spaceId: string): Promise<() => void> {
  const release = spaceImageLoader.retain(spaceId, OPERATION, { spaceId, available: true });
  await vi.advanceTimersByTimeAsync(0);
  return release;
}

const layer = (spaceId: string) => renderToStaticMarkup(<SpaceImageLayer spaceId={spaceId} />);

beforeEach(() => {
  vi.useFakeTimers();
  spaceImageLoader.clear();
  scopedSpaceQueryStore.getState().reset();
  vi.mocked(scopedSpaceAvatarImage).mockClear();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("a Space's icon over its tile", () => {
  it("draws nothing for a Space that has none, and for one the list does not know", () => {
    listSpaces([summary(SPACE_ID, null)]);
    expect(layer(SPACE_ID)).toBe("");
    expect(layer(OTHER_ID)).toBe("");
  });

  it("draws nothing while the icon is still being fetched, so the tile is never empty", () => {
    listSpaces([summary(SPACE_ID, { ...ICON, available: false })]);
    expect(layer(SPACE_ID)).toBe("");
  });

  it("draws the loaded icon as an image that fills the tile", async () => {
    listSpaces([summary(SPACE_ID, ICON)]);
    const release = await showIcon(SPACE_ID);
    const html = layer(SPACE_ID);
    expect(html).toMatch(/<img[^>]*data-scope="space-image"[^>]*src="blob:/u);
    expect(html).toContain('alt=""');
    release();
  });

  it("is shared: the header's mark and the tile show the same loaded icon, read once", async () => {
    listSpaces([summary(SPACE_ID, ICON)]);
    const release = await showIcon(SPACE_ID);
    const header = renderToStaticMarkup(<SpaceHeaderIcon spaceId={SPACE_ID} />);
    expect(header).toMatch(/<img[^>]*data-scope="space-header"[^>]*data-part="icon"[^>]*src="blob:/u);
    expect(vi.mocked(scopedSpaceAvatarImage)).toHaveBeenCalledTimes(1);
    release();
  });

  it("draws nothing once the icon is removed from the Space", async () => {
    listSpaces([summary(SPACE_ID, ICON)]);
    const release = await showIcon(SPACE_ID);
    expect(layer(SPACE_ID)).not.toBe("");
    listSpaces([summary(SPACE_ID, null)]);
    expect(layer(SPACE_ID)).toBe("");
    release();
  });
});

describe("a Space's avatar", () => {
  it("shows the loaded icon as its picture, and the Space's initials before", async () => {
    const render = () =>
      renderToStaticMarkup(
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedSpaceAvatar spaceId={SPACE_ID} name="Tokyo Crew" avatar={ICON} />
        </I18nProvider>,
      );
    const before = render();
    expect(before).toContain("TC");
    expect(byRole(before, "img", "Tokyo Crew icon")).not.toBeNull();
    const release = await showIcon(SPACE_ID);
    const after = render();
    expect(after).toMatch(/<img[^>]*class="hub-avatar-image hub-has-scope hub-scope-avatar hub-has-part hub-part-image"[^>]*src="blob:/u);
    expect(after).not.toContain(">TC<");
    release();
  });
});
