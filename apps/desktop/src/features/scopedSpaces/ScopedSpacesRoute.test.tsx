// Zustand v5's `useStore` reports `getInitialState()` (the store's value at
// module load) as its `useSyncExternalStore` server snapshot, so
// `renderToStaticMarkup` never observes anything seeded into
// `scopedSpaceQueryStore`. The route is therefore tested here for what does
// not depend on seeded store content (route-param resolution, the edge
// screens, the scene mounting without the shell), and the channel list from
// hand-built entries shaped exactly like what the store holds once a fetch
// completes.
// The dashboard integration case scripts only the base-list hook; all other reads keep that snapshot.

import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { ScopedChannelSidebar, type ScopedChannelListActions } from "./ScopedChannelSidebar";
import { ScopedSpacesEmpty, type ScopedSpacesEdge } from "./ScopedSpacesEmpty";
import { ScopedSpacesRoute } from "./ScopedSpacesRoute";
import type { ScopedQueryEntry, ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";

const scripted = vi.hoisted(() => ({ entries: null as Record<string, ScopedQueryEntry> | null }));
vi.mock("./scopedSpaceQueryStore", async (original) => {
  const actual = await original<typeof import("./scopedSpaceQueryStore")>();
  return { ...actual, useScopedSpaceQuery: (accountId: string, key: string) =>
    scripted.entries?.[key] ?? actual.useScopedSpaceQuery(accountId, key) };
});
afterEach(() => { scripted.entries = null; });

const SPACE_ID = "a".repeat(64);

function renderRouteAt(path: string, locale: "en" | "tr" = "en") {
  const element = <ScopedSpacesRoute accountId="acc-1" contacts={[]} onSnapshot={() => {}} />;
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={[path]}>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <Routes>
          <Route path="/spaces" element={element} />
          <Route path="/spaces/:spaceId" element={element} />
          <Route path="/spaces/:spaceId/channels/:channelId" element={element} />
        </Routes>
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedSpacesRoute", () => {
  it("opens a Space as its scene: the channel list loads in the nav, nothing fabricated", () => {
    const html = renderRouteAt(`/spaces/${SPACE_ID}`);
    expect(hasPart(html, "space-scene", "root")).toBe(true);
    expect(hasPart(html, "channel-list", "root")).toBe(true);
    expect(hasPart(html, "space-nav", "actions")).toBe(true);
    expect(html).toContain('data-phase="loading"');
    // Skeletons wait 150 ms (design-system 10.1): the first markup shows the phase only.
    expect(html).not.toContain("Loading channels");
    expect(html).not.toContain("scoped-space-rail");
    expect(hasPart(html, "spaces-route", "parking")).toBe(false);
    expect(hasPart(html, "space-scene", "parking-owner")).toBe(false);
  });

  it("bare /spaces shows its first-load state until the list answers", () => {
    const html = renderRouteAt("/spaces");
    expect(html).toContain('data-edge="spaces-loading"');
    expect(hasPart(html, "space-scene", "root")).toBe(false);
  });

  it("opens the dashboard and populated Nav after the base Space list answers, preserving unknown activity", () => {
    scripted.entries = {
      spaceList: { kind: "spaceList", status: "ready", requestGeneration: 1, errorCode: null, syncing: [], spaces: [{
        spaceId: SPACE_ID, name: "Tokyo Crew", ownerAccountId: null, isOwner: false, isMember: true,
        permissions: [], isAdmin: false, channelCount: 2, avatar: null, archived: false,
        keysNeedUpdate: false,
      }] },
    };
    const html = renderRouteAt("/spaces");
    expect(html).toContain('data-edge="dashboard"');
    expect(hasPart(html, "spaces-dashboard", "root")).toBe(true);
    expect(hasPart(html, "spaces-dashboard-nav", "root")).toBe(true);
    expect(byRole(html, "combobox", "Sort Spaces")).not.toBeNull();
    expect(html).toContain("Tokyo Crew");
    expect(html).toContain("Online count unavailable");
    expect(html).not.toContain("Pick a Space");
    expect(hasPart(html, "space-scene", "root")).toBe(false);
  });

  it("a hostile spaceId resolves to the invalid-link screen instead of reaching the bridge", () => {
    const html = renderRouteAt("/spaces/%3Cscript%3E");
    expect(html).toContain('data-edge="invalid"');
    expect(html).toContain("That link isn&#x27;t valid");
    expect(byRole(html, "button", "Back to Spaces")).not.toBeNull();
    expect(hasPart(html, "space-scene", "root")).toBe(false);
  });

  it("speaks Turkish on the invalid-link screen", () => {
    const html = renderRouteAt("/spaces/not-an-id", "tr");
    expect(byRole(html, "button", "Space'lere d\u00f6n")).not.toBeNull();
  });
});

describe("ScopedSpacesEmpty", () => {
  function render(edge: ScopedSpacesEdge) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedSpacesEmpty edge={edge} accountId="acc-1" />
        </I18nProvider>
      </MemoryRouter>,
    );
  }

  it("offers Create Space and Join a Space when there are no Spaces", () => {
    const html = render({ kind: "no-spaces", onCreate: () => {}, onJoin: () => {} });
    expect(byRole(html, "button", "Create Space")).not.toBeNull();
    expect(byRole(html, "button", "Join a Space")).not.toBeNull();
  });

  it("names the departed Space and leads back to Spaces", () => {
    const html = render({ kind: "departed", name: "Film Club", reason: "left", onDismiss: () => {} });
    expect(html).toContain("You&#x27;re no longer a member of Film Club.");
    expect(byRole(html, "button", "Back to Spaces")).not.toBeNull();
  });

  it("says a Space its owner deleted was deleted by its owner, and one the reader deleted just was", () => {
    const byOwner = render({ kind: "departed", name: "Film Club", reason: "deletedByOwner", onDismiss: () => {} });
    expect(byOwner).toContain("Space deleted");
    expect(byOwner).toContain("Film Club was deleted by its owner.");
    expect(byOwner).not.toContain("no longer a member");
    expect(byRole(byOwner, "button", "Back to Spaces")).not.toBeNull();
    const own = render({ kind: "departed", name: "Film Club", reason: "deleted", onDismiss: () => {} });
    expect(own).toContain("Film Club was deleted.");
    expect(own).not.toContain("by its owner");
  });
});

describe("ScopedChannelSidebar (rendering a mocked store's channels entry)", () => {
  const entry: ScopedSpaceChannelsEntry = {
    kind: "channels",
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    spaceId: "space-owned",
    categories: [{ categoryId: "cat-1", name: "General" }],
    channels: [
      {
        channelId: "ch-loose",
        name: "off-topic",
        mode: "read_write",
        channelType: "text",
        isPrivate: false,
        unreadCount: 5,
        categoryId: null,
        topic: null,
        icon: null,
        pinnedCount: 0,
        removedMemberMayRead: false,
      },
      {
        channelId: "ch-in-cat",
        name: "announcements",
        mode: "read_only",
        channelType: "text",
        isPrivate: false,
        unreadCount: 150,
        categoryId: "cat-1",
        topic: null,
        icon: null,
        pinnedCount: 0,
        removedMemberMayRead: false,
      },
      {
        channelId: "ch-private",
        name: "admins",
        mode: "read_write",
        channelType: "text",
        isPrivate: true,
        unreadCount: 0,
        categoryId: null,
        topic: null,
        icon: null,
        pinnedCount: 0,
        removedMemberMayRead: false,
      },
    ],
  };

  /** An account that manages channels: drag, menus and "+" appear for it. */
  const MANAGER: ScopedChannelListActions = {
    canManageRoles: false,
    openSettings: () => {},
    createChannel: () => {},
    createCategory: () => {},
  };

  function render(actions: ScopedChannelListActions | null, activeChannelId: string | null) {
    const path = activeChannelId === null ? "/spaces/space-owned" : `/spaces/space-owned/channels/${activeChannelId}`;
    return renderToStaticMarkup(
      <MemoryRouter initialEntries={[path]}>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedChannelSidebar
            accountId="acc-1"
            spaceId="space-owned"
            entry={entry}
            activeChannelId={activeChannelId}
            channelSettingsChannelId={null}
            actions={actions}
            onOpenStage={() => {}}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
  }

  it("groups channels as open disclosures (uncategorised first) and marks private and read-only rows", () => {
    const html = render(null, "ch-in-cat");
    const channels = html.indexOf(">Channels<");
    const general = html.indexOf(">General<");
    expect(channels).toBeGreaterThan(-1);
    expect(general).toBeGreaterThan(channels);
    expect(html.match(/aria-expanded="true"/g)).toHaveLength(2);
    expect(html.match(/aria-current="page"/g)).toHaveLength(1);
    expect(html.match(/data-active=""/g)).toHaveLength(1);
    expect(html).toContain('href="/spaces/space-owned/channels/ch-private"');
    expect(html.match(/data-private=""/g)).toHaveLength(1);
    expect(html.match(/data-read-only=""/g)).toHaveLength(1);
    expect(html).toContain(">Private channel<");
    expect(html).toContain(">Read only<");
    // Not a manager of channels: no reorder toolbar.
    expect(html).not.toContain("Move channel up");
  });

  it("badges unread counts, capped at 100+, and none on the open channel", () => {
    const open = render(null, "ch-in-cat");
    expect(open).toContain("5 unread");
    expect(open).not.toContain("100+ unread");
    const closed = render(null, null);
    expect(closed).toContain("100+ unread");
  });

  // Owner decisions (2026-09-28): on desktop a channel moves by drag and drop
  // with a live preview, or Alt+Arrow and the row's context menu; the row
  // shows no move control at all -- no buttons, no handle.
  it("lets a manager of channels drag every row itself, with no handle or move buttons on the row", () => {
    const html = render(MANAGER, null);
    expect(hasPart(html, "channel-row", "drag-handle")).toBe(false);
    expect(byRole(html, "toolbar", "Move #off-topic")).toBeNull();
    expect(html).not.toContain("Move channel up");
    expect(hasPart(html, "channel-row", "moves")).toBe(false);
  });
});
