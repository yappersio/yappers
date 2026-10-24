import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, countRole } from "../../../test/markup";

import { DmSharedContent } from "./DmSharedContent";
import { ScopedSharedContent } from "./ScopedSharedContent";

vi.mock("../ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn() },
}));

const ACCOUNT_ID = "a".repeat(64);
const PEER_ID = "b".repeat(64);

describe("the shared-content panel of a DM conversation (test round 1, T23)", () => {
  it("is titled by the person, with the three tabs and the search over names", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <DmSharedContent
          accountId={ACCOUNT_ID}
          peerAccountId={PEER_ID}
          peerName="Kenji Sato"
          onBack={() => undefined}
        />
      </I18nProvider>,
    );
    // The person's name is drawn as typed inside the title's copy.
    expect(byRole(html, "heading", "Shared with Kenji Sato")).not.toBeNull();
    expect(html).toContain('<span data-user-text="">Kenji Sato</span>');
    expect(countRole(html, "tab")).toBe(3);
    expect(byRole(html, "button", "Back to profile")).not.toBeNull();
    expect(html).toContain("Search file names");
  });

  it("speaks Turkish", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="tr" systemLanguages={["tr"]}>
        <DmSharedContent
          accountId={ACCOUNT_ID}
          peerAccountId={PEER_ID}
          peerName="Kenji Sato"
          onBack={() => undefined}
        />
      </I18nProvider>,
    );
    expect(byRole(html, "heading", "Kenji Sato ile payla\u{15f}\u{131}lanlar")).not.toBeNull();
  });
});

describe("the shared-content panel of a Space channel", () => {
  it("is titled by the channel, in the same panel", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedSharedContent
          spaceId={"c".repeat(64)}
          channelId={"d".repeat(64)}
          channelName="general"
          naming={{
            localAccountId: ACCOUNT_ID,
            localName: null,
            youLabel: "You",
            contacts: [],
            memberNames: new Map(),
          }}
          signal={null}
          onShow={() => Promise.resolve("loaded")}
          onBack={() => undefined}
        />
      </I18nProvider>,
    );
    expect(byRole(html, "heading", "Shared in #general")).not.toBeNull();
    expect(html).toContain('<span data-user-text="">general</span>');
    expect(html).toContain('data-shared-scope="channel"');
    expect(byRole(html, "button", "Back to members")).not.toBeNull();
    expect(countRole(html, "tab")).toBe(3);
  });
});
