import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { ScopedChannelSidebar, type ScopedChannelListActions } from "./ScopedChannelSidebar";
import { startRowDrag } from "./ScopedChannelMoveControls";
import type { ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "space-a";
const TRIPS = "cat-trips";

function channel(
  channelId: string,
  name: string,
  overrides: Partial<ScopedChannelSummary> = {},
): ScopedChannelSummary {
  return {
    channelId,
    name,
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
    ...overrides,
  };
}

const ENTRY: ScopedSpaceChannelsEntry = {
  kind: "channels",
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  spaceId: SPACE_ID,
  categories: [{ categoryId: TRIPS, name: "Trips" }],
  channels: [
    channel("general", "general", { unreadCount: 3 }),
    channel("random", "random"),
    channel("planning", "planning", { categoryId: TRIPS, unreadCount: 12 }),
    channel("lounge", "Lounge", { channelType: "voice", categoryId: TRIPS, unreadCount: 2 }),
  ],
};

const MANAGER: ScopedChannelListActions = {
  canManageRoles: false,
  openSettings: () => {},
  createChannel: () => {},
  createCategory: () => {},
};

function render(
  actions: ScopedChannelListActions | null,
  activeChannelId: string | null = null,
  locale: "en" | "tr" = "en",
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedChannelSidebar
          accountId="acc-1"
          spaceId={SPACE_ID}
          entry={ENTRY}
          activeChannelId={activeChannelId}
          channelSettingsChannelId={null}
          actions={actions}
          onOpenStage={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedChannelSidebar: what an account that manages channels sees (T29b, T29c)", () => {
  it("a menu item click never moves a channel", () => {
    // A portal press bubbles to the React row even though the item lives outside its DOM.
    class Target {
      closest() { return null; }
    }
    vi.stubGlobal("Node", Target);
    vi.stubGlobal("Element", Target);
    const link = new Target();
    const menuItem = new Target();
    const row = { contains: (target: Target) => target === link, style: {} };
    const list = {
      parentElement: null,
      querySelectorAll: () => [{
        dataset: { categoryId: TRIPS },
        getBoundingClientRect: () => ({ top: 20, bottom: 80 }),
        querySelectorAll: () => [],
        querySelector: () => null,
      }],
    };
    const host = Object.assign(new EventTarget(), {
      requestAnimationFrame: () => 1, cancelAnimationFrame: vi.fn(), setTimeout, clearTimeout,
    });
    vi.stubGlobal("window", host);
    const events = { started: vi.fn(), over: vi.fn(), dropped: vi.fn(), ended: vi.fn() };
    function press(target: Target) {
      const down = { pointerId: 1, clientX: 10, clientY: 25, pointerType: "mouse", button: 0 };
      startRowDrag(
        { ...down, currentTarget: row, target, nativeEvent: down } as unknown as Parameters<typeof startRowDrag>[0],
        list as unknown as HTMLElement, "general", events,
      );
      // Even a slight wobble over another category clears the drag threshold.
      for (const type of ["pointermove", "pointerup", "click"]) {
        host.dispatchEvent(Object.assign(new Event(type), down, { clientY: 30 }));
      }
    }
    press(menuItem);
    expect(events.started).not.toHaveBeenCalled();
    expect(events.dropped).not.toHaveBeenCalled();
    press(link);
    expect(events.dropped).toHaveBeenCalledWith(expect.objectContaining({ categoryId: TRIPS }));
  });

  it("gives every category header a plus that creates a channel in it", () => {
    const html = render(MANAGER);
    expect(byRole(html, "button", "Create a channel in Trips")).not.toBeNull();
    expect(byRole(html, "button", "Create a channel in Channels")).not.toBeNull();
    expect(html.match(/data-part="category-tool"/g)).toHaveLength(2);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("shows a reader who may not manage channels no plus, and only the desktop Workspace menu on rows", () => {
    const html = render(null);
    expect(html).not.toContain("Create a channel in");
    expect(hasPart(html, "channel-list", "category-tool")).toBe(false);
    // Every row, voice included, offers "Open in workspace" on the desktop.
    expect(html.match(/aria-haspopup="menu"/g)).toHaveLength(4);
  });

  it("gives a reader on a phone a menu on the text rows only (mute), since phones have no Workspace", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    const html = render(null);
    // general, random and planning; the voice Lounge has nothing to mute.
    expect(html.match(/aria-haspopup="menu"/g)).toHaveLength(3);
  });

  it("gives a manager's rows an actions menu, text and voice alike", () => {
    const html = render(MANAGER);
    // general, random, planning and the Lounge; the gear on the open row is not a menu.
    expect(html.match(/aria-haspopup="menu"/g)).toHaveLength(4);
  });

  it("speaks Turkish", () => {
    const html = render(MANAGER, null, "tr");
    expect(byRole(html, "button", "Trips kategorisinde kanal oluştur")).not.toBeNull();
  });
});

describe("ScopedChannelSidebar: the unread circle (T40)", () => {
  it("draws a circle on every channel with unread messages, voice included, and none on the rest", () => {
    const html = render(null);
    expect(html.match(/data-scope="unread-count" data-part="root"/g)).toHaveLength(3);
    expect(html).toContain("3 unread");
    expect(html).toContain("12 unread");
    expect(html).toMatch(/(?<![0-9])2 unread/u);
  });

  it("makes a one-digit count a circle and a longer one a pill", () => {
    const html = render(null);
    expect(html.match(/data-digits="1"/g)).toHaveLength(2);
    expect(html.match(/data-digits="many"/g)).toHaveLength(1);
  });

  it("leaves the open channel bare, since it is being read, voice or text", () => {
    const text = render(null, "general");
    expect(text.match(/data-part="root" data-digits/g)).toHaveLength(2);
    expect(text).not.toContain("3 unread");
    const voice = render(null, "lounge");
    expect(voice).not.toMatch(/(?<![0-9])2 unread/u);
    expect(voice).toContain("3 unread");
  });

  it("marks a row that holds unread messages so its name can stand out", () => {
    const html = render(null);
    expect(html.match(/data-unread=""/g)).toHaveLength(2);
  });

  it("reads the count aloud in Turkish too", () => {
    expect(render(null, null, "tr")).toContain("12 okunmamış");
  });
});
