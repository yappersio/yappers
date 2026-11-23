// The Space room header and the shell's title bar share one context column (owner report
// 2026-11-23): on a text channel the room header's people icon is the only visible control, its
// pressed and expanded state follows the panel, and the shell's title-bar toggle stays mounted
// in its slot, hidden, so nothing moves.

import { renderToStaticMarkup } from "react-dom/server";
import type { ReactElement } from "react";
import { describe, expect, it } from "vitest";

import { shellMessages as enShell } from "../../i18n/catalogs/en/shell";
import { scopedSpacesMessages as enSpaces } from "../../i18n/catalogs/en/scopedSpaces";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isExpanded, isPressed } from "../../test/markup";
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
  it("shows only the room header's people icon but keeps the shell toggle in its slot", () => {
    const owns = channelHeaderOwnsContextToggle("text");
    expect(owns).toBe(true);
    const html = render(
      <>
        {roomHeader(true, "hub-shell-context")}
        <HeaderActivityToggle shown docked onToggle={() => undefined} hidden={owns} />
      </>,
    );
    expect(byRole(html, "button", enSpaces.members)).not.toBeNull();
    const shellToggle = byRole(html, "button", enShell.context.hide);
    expect(shellToggle).not.toBeNull();
    expect(shellToggle?.attrs["data-shell-part"]).toBe("context-toggle");
    expect(shellToggle?.attrs["data-hidden"]).toBe("");
    expect(shellToggle?.attrs["aria-hidden"]).toBe("true");
    expect(shellToggle?.attrs.tabindex).toBe("-1");
    expect(html).not.toContain("context-toggle-placeholder");
  });

  it("keeps the shell's title-bar toggle visible where no room header draws one", () => {
    for (const type of ["voice", "app", null] as const) {
      expect(channelHeaderOwnsContextToggle(type)).toBe(false);
    }
    const shown = render(
      <HeaderActivityToggle shown={false} docked={false} onToggle={() => undefined}
        hidden={channelHeaderOwnsContextToggle(null)} />,
    );
    const toggle = byRole(shown, "button", enShell.context.show);
    expect(toggle).not.toBeNull();
    expect(toggle?.attrs["data-hidden"]).toBeUndefined();
    expect(toggle?.attrs["aria-hidden"]).toBeUndefined();
    expect(toggle?.attrs.tabindex).toBeUndefined();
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
