// Zustand v5's `useStore` reports `getInitialState()` (the store's value at
// module load, frozen forever) as its `useSyncExternalStore` server
// snapshot, not `getState()` -- so `renderToStaticMarkup` can never observe
// anything written into `scopedSpaceQueryStore` after import time, no
// matter what a test seeds into it first. `ScopedSpacesRoute` itself is
// therefore only tested here for the parts that do not depend on seeded
// store content: route-param resolution (which selection panes mount) and
// the invalid-link state. "Renders the rail and channels from a mocked
// store/bridge" is tested by rendering `ScopedSpaceRail`/
// `ScopedChannelSidebar` directly from hand-built props shaped exactly like
// what the store holds once a fetch completes -- the same
// prop-driven-presentational pattern `SpaceLibrary.test.tsx` already uses
// for the equivalent legacy piece, and the reason those two components take
// `entry`/`spaces`/`channels` as props instead of reading the store
// themselves.

import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { ScopedChannelSidebar, type ScopedSidebarVoice } from "./ScopedChannelSidebar";
import { ScopedSpaceRail } from "./ScopedSpaceRail";
import { ScopedSpacesRoute } from "./ScopedSpacesRoute";
import type { ScopedQueryEntry, ScopedSpaceChannelsEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);

/** A Space whose sidebar shows no voice activity. */
const NO_VOICE: ScopedSidebarVoice = {
  participants: {},
  connectedChannelId: null,
  joiningChannelId: null,
  busy: false,
  speaking: new Set(),
  participantName: (participant) => participant.accountId.slice(0, 12),
  onJoin: () => {},
};

function renderRouteAt(path: string) {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={[path]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <Routes>
          <Route
            path="/spaces"
            element={
              <ScopedSpacesRoute accountId="acc-1" contacts={[]} onSnapshot={() => {}} />
            }
          />
          <Route
            path="/spaces/:spaceId"
            element={
              <ScopedSpacesRoute accountId="acc-1" contacts={[]} onSnapshot={() => {}} />
            }
          />
          <Route
            path="/spaces/:spaceId/channels/:channelId"
            element={
              <ScopedSpacesRoute accountId="acc-1" contacts={[]} onSnapshot={() => {}} />
            }
          />
        </Routes>
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedSpacesRoute", () => {
  it("selecting a Space by route mounts the channel sidebar alongside the rail", () => {
    const html = renderRouteAt(`/spaces/${SPACE_ID}`);
    expect(html).toContain("scoped-space-rail");
    expect(html).toContain("scoped-channel-sidebar");
    // Nothing has been fetched yet (no effect runs during this render), so
    // both panes show their loading state rather than fabricated content.
    expect(html).toContain("Loading Spaces");
    expect(html).toContain("Loading channels");
  });

  it("bare /spaces mounts only the rail", () => {
    const html = renderRouteAt("/spaces");
    expect(html).toContain("scoped-space-rail");
    expect(html).not.toContain("scoped-channel-sidebar");
    expect(html).toContain("Select a Space");
  });

  it("a hostile spaceId resolves to the invalid-link state instead of reaching the bridge", () => {
    const html = renderRouteAt("/spaces/%3Cscript%3E");
    expect(html).toContain("That link isn&#x27;t valid");
    expect(html).not.toContain("scoped-space-rail");
  });
});

describe("ScopedSpaceRail (rendering a mocked store's Space-list entry)", () => {
  it("renders every Space's name, marks the owner and the active selection", () => {
    const entry: ScopedQueryEntry = {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 1,
      errorCode: null,
      spaces: [
        {
          spaceId: "space-owned",
          name: "My Space",
          ownerAccountId: "acc-1",
          isOwner: true,
          isMember: true,
          permissions: ["manage_roles", "send_message", "view_channel"],
          isAdmin: false,
          channelCount: 2,
          avatar: null,
          archived: false,
        },
        {
          spaceId: "space-joined",
          name: "Friend's Space",
          ownerAccountId: "acc-2",
          isOwner: false,
          isMember: true,
          permissions: ["send_message", "view_channel"],
          isAdmin: false,
          channelCount: 1,
          avatar: null,
          archived: false,
        },
      ],
    };
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedSpaceRail
            accountId="acc-1"
            entry={entry}
            spaces={entry.spaces}
            activeSpaceId="space-owned"
          />
        </I18nProvider>
      </MemoryRouter>,
    );

    expect(html).toContain("My Space");
    expect(html).toContain("Friend&#x27;s Space");
    expect(html).toContain(">Owner<");
    expect(html).toContain('href="/spaces/space-owned"');
    expect(html).toContain('data-active="true"');
    expect(html).not.toContain("Loading Spaces");
  });

  it("shows the empty state once a successful fetch returned no Spaces", () => {
    const entry: ScopedQueryEntry = {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 1,
      errorCode: null,
      spaces: [],
    };
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedSpaceRail accountId="acc-1" entry={entry} spaces={[]} activeSpaceId={null} />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toContain("No Spaces yet");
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
        pinnedCount: 0,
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
        pinnedCount: 0,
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
        pinnedCount: 0,
      },
    ],
  };

  it("groups channels under their categories (uncategorised first), badges unread counts and locks a private channel", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedChannelSidebar
            accountId="acc-1"
            spaceId="space-owned"
            isOwner={false}
            canOpenSettings={false}
            entry={entry}
            activeChannelId="ch-in-cat"
            activeSidePanel={null}
            onOpenMembers={() => {}}
            onOpenSettings={() => {}}
            channelSettingsChannelId={null}
            onOpenChannelSettings={null}
            voice={NO_VOICE}
          />
        </I18nProvider>
      </MemoryRouter>,
    );

    expect(html).toContain("off-topic");
    expect(html).toContain("announcements");
    expect(html).toContain("admins");
    expect(html).toContain("General");
    // Unread ceiling: 150 saturates the backend's 100-message counting cap.
    expect(html).toContain('aria-label="5 unread"');
    expect(html).toContain('aria-label="100+ unread"');
    // ADR 0055 plan slice S36c: every listed channel is one the account
    // reads, so every row links; a private one carries a lock and says so.
    expect(html).toContain('href="/spaces/space-owned/channels/ch-private"');
    expect(html.match(/data-private="true"/g)).toHaveLength(1);
    expect(html).toContain(">Private channel<");
    expect(html).not.toContain("No access");
    expect(html).toContain('href="/spaces/space-owned/channels/ch-in-cat"');
    expect(html).toContain('data-active="true"');
    // Not the Space owner: no create-channel trigger, no Space settings
    // trigger, and no per-channel reorder controls.
    expect(html).not.toContain("Create channel");
    expect(html).not.toContain("Space settings");
    expect(html).not.toContain("Move channel up");
    // Members remains visible to every member, owner or not.
    expect(html).toContain("Members");
  });

  it("shows the create-channel trigger, Space settings and per-channel reorder controls only for the Space owner", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedChannelSidebar
            accountId="acc-1"
            spaceId="space-owned"
            isOwner={true}
            canOpenSettings={true}
            entry={entry}
            activeChannelId={null}
            activeSidePanel={null}
            onOpenMembers={() => {}}
            onOpenSettings={() => {}}
            channelSettingsChannelId={null}
            onOpenChannelSettings={null}
            voice={NO_VOICE}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toContain("Create channel");
    expect(html).toContain("Space settings");
    expect(html).toContain("Move channel up");
    expect(html).toContain("Move channel down");
    expect(html).toContain("Move to category");
  });

  // ADR 0055 plan slice S36b: Space settings opens to a `manage_roles` holder
  // for its Roles section; channel authoring stays the owner's.
  it("shows Space settings, and nothing else of the owner's, to a member who may manage roles", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedChannelSidebar
            accountId="acc-1"
            spaceId="space-owned"
            isOwner={false}
            canOpenSettings={true}
            entry={entry}
            activeChannelId={null}
            activeSidePanel="settings"
            onOpenMembers={() => {}}
            onOpenSettings={() => {}}
            channelSettingsChannelId={null}
            onOpenChannelSettings={null}
            voice={NO_VOICE}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toContain("Space settings");
    expect(html).not.toContain("Create channel");
    expect(html).not.toContain("Move channel up");
  });
});
