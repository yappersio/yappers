// An icon id the library does not have (a newer client's, or garbage) never throws and never
// blocks the channel header or its row's sign: the default glyph is drawn instead.

import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";
import { hasPart } from "../../test/markup";

import { ScopedChannelHeader } from "./ScopedChannelHeader";

function channel(icon: string | null): ScopedChannelSummary {
  return {
    channelId: "b".repeat(64), name: "general", mode: "read_write", channelType: "text", isPrivate: false,
    unreadCount: 0, categoryId: null, topic: null, icon, pinnedCount: 0, removedMemberMayRead: false,
  };
}

function render(summary: ScopedChannelSummary): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelHeader spaceId={"a".repeat(64)} channel={summary} categoryName={null} membersOpen={false}
        onToggleMembers={() => undefined} pinsOpen={false} onTogglePins={() => undefined} sharedOpen={false}
        onToggleShared={() => undefined} searchOpen={false} onSearchOpenChange={() => undefined}
        onSearchSubmitted={() => undefined} onEnterResults={() => undefined} searchRef={null} />
    </I18nProvider>,
  );
}

describe("the channel header with an icon id the library lacks", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  it.each(["pizza-from-a-newer-client", "constructor", "__proto__", "x".repeat(60), "../../etc", "UPPER", ""])(
    "draws the default glyph and the title for %j",
    (id) => {
      const html = render(channel(id));
      expect(html).toContain('data-part="title"');
      expect(hasPart(html, "channel-header", "icon")).toBe(true);
      expect(html).not.toContain('data-custom=""');
    },
  );

  it("draws a custom icon the library has", () => {
    expect(render(channel("pizza"))).toContain('data-custom=""');
  });
});
