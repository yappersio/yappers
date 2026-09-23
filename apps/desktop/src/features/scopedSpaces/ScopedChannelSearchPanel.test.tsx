import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedChannelSearchPanel } from "./ScopedChannelSearchPanel";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

// Zustand v5's `useStore` reports `getInitialState()` as its
// `useSyncExternalStore` server snapshot, not `getState()`, so
// `renderToStaticMarkup` can never observe anything seeded into
// `scopedSearchStore` after import time -- the same caveat
// `ScopedSpacesRoute.test.tsx` documents for its own store. This only
// exercises the panel's initial "prompt" render (nothing store-driven),
// which is genuinely accurate under `getInitialState()` since a fresh
// channel key has no cached entry either way; the query/paging/generation
// logic itself is covered directly in `scopedSearchQuery.test.ts`.
describe("ScopedChannelSearchPanel", () => {
  it("opens on a query field and a prompt, not a fabricated loading or result state", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedChannelSearchPanel
          accountId="acc-1"
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          channelName="general"
          onClose={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("Search messages");
    expect(html).toContain("Search in #general");
    expect(html).toContain("Search this channel");
    expect(html).not.toContain("scoped-search-results");
    expect(html).not.toContain("No messages matched");
  });
});
