// The Space room header and the shell's title bar share one context column (owner report
// 2026-11-23): on a text channel the room header's people icon is the only control, its pressed
// and expanded state follows the panel, and the title bar keeps the toggle's box empty.

import { renderToStaticMarkup } from "react-dom/server";
import type { ReactElement } from "react";
import { describe, expect, it } from "vitest";

import { shellMessages as enShell } from "../../i18n/catalogs/en/shell";
import { scopedSpacesMessages as enSpaces } from "../../i18n/catalogs/en/scopedSpaces";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, isExpanded, isPressed } from "../../test/markup";
import { HeaderActivityToggle } from "../../app/shell/TitleStrip";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { ScopedChannelHeader } from "./ScopedChannelHeader";
import { channelHeaderOwnsContextToggle } from "./membersPanelControl";

function channel(): ScopedChannelSummary {
  return {
    channelId: "channel-general",
    name: "general",
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
  };
}

function roomHeader(membersOpen: boolean, membersControlsId: string | null) {
  return (
    <ScopedChannelHeader
      spaceId="space-tokyo"
      channel={channel()}
      categoryName={null}
      membersOpen={membersOpen}
      onToggleMembers={() => undefined}
      membersControlsId={membersControlsId}
      pinsOpen={false}
      onTogglePins={() => undefined}
      sharedOpen={false}
      onToggleShared={() => undefined}
      searchOpen={false}
      onSearchOpenChange={() => undefined}
      onSearchSubmitted={() => undefined}
      onEnterResults={() => undefined}
      searchRef={null}
    />
  );
}

function render(element: ReactElement): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{element}</I18nProvider>,
  );
}

describe("one control for the members panel", () => {
  it("renders only the room header's people icon on a Space text channel", () => {
    const owns = channelHeaderOwnsContextToggle("text");
    expect(owns).toBe(true);
    const html = render(
      <>
        {roomHeader(true, "hub-shell-context")}
        <HeaderActivityToggle shown docked onToggle={() => undefined} hidden={owns} />
      </>,
    );
    expect(byRole(html, "button", enSpaces.members)).not.toBeNull();
    expect(byRole(html, "button", enShell.context.hide)).toBeNull();
    expect(byRole(html, "button", enShell.context.show)).toBeNull();
    expect(countRole(html, "button")).toBeGreaterThan(0);
    expect(html).toContain('data-shell-part="context-toggle-placeholder"');
  });

  it("keeps the shell's title-bar toggle where no room header draws one", () => {
    for (const type of ["voice", "app", null] as const) {
      expect(channelHeaderOwnsContextToggle(type)).toBe(false);
    }
    const shown = render(
      <HeaderActivityToggle shown={false} docked={false} onToggle={() => undefined}
        hidden={channelHeaderOwnsContextToggle(null)} />,
    );
    expect(byRole(shown, "button", enShell.context.show)).not.toBeNull();
    expect(shown).not.toContain('data-shell-part="context-toggle-placeholder"');
  });

  it("keeps the room icon's active state and its expanded column in step with the panel", () => {
    const open = render(roomHeader(true, "hub-shell-context"));
    expect(isPressed(open, enSpaces.members)).toBe(true);
    expect(isExpanded(open, enSpaces.members)).toBe(true);
    expect(byRole(open, "button", enSpaces.members)?.attrs["aria-controls"]).toBe("hub-shell-context");

    const closed = render(roomHeader(false, "hub-shell-context"));
    expect(isPressed(closed, enSpaces.members)).toBe(false);
    expect(isExpanded(closed, enSpaces.members)).toBe(false);
    expect(byRole(closed, "button", enSpaces.members)?.attrs["aria-controls"]).toBe("hub-shell-context");
  });
});
