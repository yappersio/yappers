import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";
import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { canonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedSpaceAvatarEditor } from "./ScopedSpaceAvatarEditor";
import { spaceImageLoader } from "./spaceImages";

vi.mock("../../bridge/scopedAvatarBridge", () => ({
  scopedFetchSpaceAvatar: vi.fn(async () => ({ fetched: true })),
  scopedSpaceAvatarImage: vi.fn(),
  scopedSetSpaceAvatar: vi.fn(),
  scopedClearSpaceAvatar: vi.fn(),
}));

const { scopedSpaceAvatarImage, scopedFetchSpaceAvatar } = await import("../../bridge/scopedAvatarBridge");

const SPACE_ID = "a".repeat(64);
const ICON: ScopedSpaceAvatarSummary = {
  operationId: "c".repeat(64),
  mediaType: "image/png",
  pixelWidth: 8,
  pixelHeight: 8,
  encodedBytes: 3,
  available: true,
};

function render(avatar: ScopedSpaceAvatarSummary | null, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedSpaceAvatarEditor spaceId={SPACE_ID} spaceName="Tokyo Crew" avatar={avatar} />
    </I18nProvider>,
  );
}

const UNLOADED = { loadState: { kind: "loading" }, revision: -1, refreshState: { kind: "idle" } } as const;

function networkSnapshot(state: "ready" | "error"): AppSnapshot {
  return {
    revision: 1,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state },
      mailbox: { state: "ready" },
    },
    account: { state: "uninitialized", pairing: null },
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  spaceImageLoader.clear();
  vi.mocked(scopedSpaceAvatarImage).mockReset();
  vi.mocked(scopedFetchSpaceAvatar).mockClear();
  canonicalStore.setState(UNLOADED);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the Space icon editor", () => {
  it("offers Set icon and the hint for a Space with no icon, and nothing to remove", () => {
    const html = render(null);
    expect(html).toContain("Tokyo Crew icon");
    expect(html).toContain("Set icon");
    expect(html).not.toContain("Remove icon");
    expect(html).toContain("Choose any picture; it is cropped square.");
    // Any picture opens in the crop dialog; the backend's PNG and JPEG rule is met by what it writes.
    expect(html).toContain('accept="image/png,image/jpeg,image/webp,image/gif,image/bmp"');
  });

  it("offers Remove icon once the Space has one", () => {
    expect(render(ICON)).toContain("Remove icon");
  });

  it("says the icon is being fetched from other members while it loads", async () => {
    vi.mocked(scopedSpaceAvatarImage).mockReturnValue(new Promise(() => undefined));
    const release = spaceImageLoader.retain(SPACE_ID, ICON.operationId, { spaceId: SPACE_ID, available: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(render({ ...ICON, available: false })).toContain("Fetching the icon from other members");
    release();
  });

  it("says the fetch failed and is being retried, instead of showing a plain fallback for good", async () => {
    vi.mocked(scopedFetchSpaceAvatar).mockRejectedValue({ code: "scoped_network_unavailable" });
    const release = spaceImageLoader.retain(SPACE_ID, ICON.operationId, { spaceId: SPACE_ID, available: false });
    await vi.advanceTimersByTimeAsync(0);
    const html = render({ ...ICON, available: false });
    expect(html).toContain("The icon could not be fetched yet. Trying again");
    release();
  });

  it("says a change reaches the other members later when this device is offline", () => {
    canonicalStore.getState().acceptSnapshot(networkSnapshot("error"));
    expect(render(null)).toContain("You&#x27;re offline. The icon is shared when you&#x27;re back.");
    canonicalStore.setState(UNLOADED);
    canonicalStore.getState().acceptSnapshot(networkSnapshot("ready"));
    expect(render(null)).not.toContain("You&#x27;re offline");
  });

  it("is translated", () => {
    const html = render(ICON, "tr");
    expect(html).toContain("Tokyo Crew simgesi");
    expect(html).toContain("Simge ayarla");
    expect(html).toContain("Simgeyi kaldır");
    expect(html).toContain("Space&#x27;teki herkes görür.");
  });
});
