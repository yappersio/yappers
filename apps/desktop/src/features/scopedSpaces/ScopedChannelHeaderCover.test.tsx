// The channel cover behind the stage header: nothing drawn (and no new DOM) without one, nothing
// before the image is on this device, nothing once it failed, and the header's height never
// depends on it.

import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedCoverSummary } from "../../bridge/scopedCoverBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { hasPart } from "../../test/markup";

import { coverImageLoader, coverKey } from "./coverImages";
import { ScopedChannelHeader } from "./ScopedChannelHeader";

vi.mock("../../bridge/scopedCoverBridge", () => ({
  scopedFetchSpaceBanner: vi.fn(async () => ({ fetched: true })),
  scopedSpaceBannerImage: vi.fn(async () => ({ image: null })),
  scopedFetchChannelCover: vi.fn(async () => ({ fetched: true })),
  scopedChannelCoverImage: vi.fn(async () => ({ image: null })),
}));
const { scopedChannelCoverImage, scopedFetchChannelCover } = await import("../../bridge/scopedCoverBridge");

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const css = readFileSync(new URL("../../styles/features/photos.css", import.meta.url), "utf8");
const layout = readFileSync(new URL("../../styles/features/spaces-channel.css", import.meta.url), "utf8");

const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const OPERATION = "c".repeat(64);
const cover: ScopedCoverSummary = {
  operationId: OPERATION, mediaType: "image/jpeg", pixelWidth: 1600, pixelHeight: 400,
  encodedBytes: 5, focalX: 30, focalY: 70, available: false,
};

function channel(withCover: ScopedCoverSummary | undefined): ScopedChannelSummary {
  return {
    channelId: CHANNEL, name: "general", mode: "read_write", channelType: "text", isPrivate: false,
    unreadCount: 0, categoryId: null, topic: "A topic", icon: null, pinnedCount: 0, removedMemberMayRead: false,
    ...(withCover === undefined ? {} : { cover: withCover }),
  };
}

function render(summary: ScopedChannelSummary): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelHeader spaceId={SPACE} channel={summary} categoryName={null} membersOpen={false}
        onToggleMembers={() => undefined} pinsOpen={false} onTogglePins={() => undefined} sharedOpen={false}
        onToggleShared={() => undefined} searchOpen={false} onSearchOpenChange={() => undefined}
        onSearchSubmitted={() => undefined} onEnterResults={() => undefined} searchRef={null} />
    </I18nProvider>,
  );
}

/** Shows the cover as a header would: retained at its version, loaded once the timers ran. */
async function show(): Promise<() => void> {
  const release = coverImageLoader.retain(coverKey(SPACE, CHANNEL), OPERATION, { spaceId: SPACE, channelId: CHANNEL, available: false });
  await vi.advanceTimersByTimeAsync(0);
  return release;
}

beforeEach(() => {
  vi.useFakeTimers();
  coverImageLoader.clear();
  vi.mocked(scopedFetchChannelCover).mockClear();
  vi.mocked(scopedChannelCoverImage).mockReset().mockResolvedValue({
    image: { mediaType: "image/jpeg", pixelWidth: 1600, pixelHeight: 400, dataBase64: "AQID" },
  });
});
afterEach(() => {
  coverImageLoader.clear();
  vi.useRealTimers();
});

describe("the channel header's cover", () => {
  it("adds nothing to a header without one", () => {
    const html = render(channel(undefined));
    expect(html).not.toContain("data-cover");
    expect(hasPart(html, "channel-header", "cover")).toBe(false);
    expect(hasPart(html, "channel-header", "cover-image")).toBe(false);
  });

  it("keeps the header as it is until the image is on this device", async () => {
    const before = render(channel(cover));
    expect(hasPart(before, "channel-header", "cover")).toBe(false);
    const release = await show();
    // The ciphertext was not held: it is fetched first, then read.
    expect(vi.mocked(scopedFetchChannelCover)).toHaveBeenCalledWith(SPACE, CHANNEL);
    const after = render(channel(cover));
    expect(hasPart(after, "channel-header", "cover")).toBe(true);
    expect(after).toContain('src="blob:');
    // The focal point is the image's object-position, and it fades in only after it decoded.
    expect(after).toContain("object-position:30% 70%");
    expect(after).not.toContain('data-ready=""');
    release();
  });

  it("draws the same header around the cover, whether or not it loaded", async () => {
    // Static rendering hoists the image's preload link out of the header: it is not the header's DOM.
    const strip = (html: string) => html.replace(/<link[^>]*\/>/, "").replace(/<span[^>]*data-part="cover"[\s\S]*?<\/span>/, "").replace(' data-cover=""', "");
    const bare = render(channel(undefined));
    const release = await show();
    expect(strip(render(channel(cover)))).toBe(bare);
    release();
  });

  it("draws no cover once its image failed to load", async () => {
    vi.mocked(scopedChannelCoverImage).mockRejectedValue(new Error("no peer"));
    const release = await show();
    expect(coverImageLoader.snapshot(coverKey(SPACE, CHANNEL)).status).toBe("failed");
    const html = render(channel(cover));
    expect(hasPart(html, "channel-header", "cover")).toBe(false);
    expect(html).toContain('data-part="title"');
    release();
  });
});

describe("the cover's styling", () => {
  it("fills the header without taking part in its layout", () => {
    const rule = /\.hub-scope-channel-header\.hub-part-cover \{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toContain("position: absolute");
    expect(rule).toContain("inset: 0");
    expect(rule).toContain("mask-image");
    expect(rule).toContain("opacity: 0");
  });

  it("leaves the header's own fixed height alone", () => {
    const rule = /\.hub-scope-channel-header\.hub-part-root \{([^}]*)\}/.exec(layout)?.[1] ?? "";
    expect(rule).toContain("block-size: var(--hub-layout-header-h)");
    expect(css).not.toMatch(/\.hub-scope-channel-header\.hub-part-root\[data-cover\] \{[^}]*(block-size|height)/);
  });
});
