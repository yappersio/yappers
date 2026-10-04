// Markup tests of the shell's views (design-system 6.6, 9): each view is
// rendered with renderToStaticMarkup in en and tr and asserted by role,
// accessible name and anatomy hooks, never by tag or class.

import { createRef, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter, StaticRouterProvider, createStaticHandler, createStaticRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ProfileSnapshot } from "../../bridge/backend";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { shellMessages as enShell } from "../../i18n/catalogs/en/shell";
import { shellMessages as trShell } from "../../i18n/catalogs/tr/shell";
import { RouteError } from "../router/RouteError";
import { defaultSpacePlace } from "../../state/appearance/spaceArtStore";
import { byRole, countRole, hasPart, isPressed } from "../../test/markup";
import { SpaceHeader } from "./decor-defaults/SpaceHeader";
import { SpacePeek } from "./decor-defaults/SpacePeek";
import { SpaceSwitcher } from "./decor-defaults/SpaceSwitcher";
import { IdentityStrip } from "./IdentityStrip";
import {
  ContextSlot,
  DEFAULT_OPT_INS,
  NavSlot,
  ShellMetricsContext,
  StageHeaderSlot,
  StageNoticeSlot,
  shouldDockContext,
  STAGE_MIN_WITH_CONTEXT,
  type ShellMetrics,
} from "./RegionSlots";
import { shellRouteLabel, shellRouteOf } from "./shellRoute";
import { StageFrame } from "./StageFrame";
import { StatusPill, statusDetails } from "./StatusPill";
import type { SwitcherItem, SwitcherSpaceItem } from "./switcherModel";
import { SystemNav, unreadDirectMessages } from "./SystemNav";
import { Brand } from "./TitleStrip";
import type { SwitcherItemBindings, SwitcherProps } from "./useSwitcherItem";
import { WindowChromeStrip } from "./WindowChromeStrip";
import { WindowControls } from "./WindowControls";

type Locale = "en" | "tr";

function render(element: ReactElement, locale: Locale = "en", path = "/home"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <StaticRouter location={path}>{element}</StaticRouter>
    </I18nProvider>,
  );
}

function space(spaceId: string, name: string, extra: Partial<SwitcherSpaceItem> = {}): SwitcherSpaceItem {
  return {
    kind: "space",
    id: `space:${spaceId}`,
    ref: { kind: "space", spaceId },
    pinned: false,
    folderId: null,
    docked: false,
    spaceId,
    name,
    place: defaultSpacePlace(spaceId),
    code: name.slice(0, 3),
    avatar: null,
    channelCount: 4,
    unread: null,
    attention: null,
    voiceLive: null,
    refreshing: false,
    owner: false,
    syncing: null,
    canManage: false,
    ...extra,
  };
}

function switcherProps(
  items: SwitcherItem[],
  currentId: string | null,
  status: SwitcherProps["status"] = "ready",
): SwitcherProps {
  const noop = () => undefined;
  return {
    items,
    currentId,
    orientation: "horizontal",
    label: "Spaces",
    status,
    onRetry: noop,
    onActivate: noop,
    onPrepare: noop,
    onContextMenu: noop,
    accountId: "account-a",
    itemProps: (index): SwitcherItemBindings => {
      const item = items[index];
      return {
        ref: noop,
        tabIndex: item.id === currentId || (currentId === null && index === 0) ? 0 : -1,
        "aria-label": item.kind === "space" ? item.name : item.id,
        "aria-current": item.id === currentId ? "page" : undefined,
        "data-switcher-item": item.id,
        "data-kind": item.kind,
        onClick: noop,
        onKeyDown: noop,
        onFocus: noop,
        onContextMenu: noop,
        onPointerEnter: noop,
        onPointerLeave: noop,
        onPointerDown: noop,
        onPointerMove: noop,
        onPointerUp: noop,
        onPointerCancel: noop,
        onLostPointerCapture: noop,
        onDragStart: noop,
      };
    },
  };
}

describe("route slots", () => {
  it("render their children in place without a shell", () => {
    const html = render(
      <>
        <NavSlot label="Channels" header={<h2>Tokyo Crew</h2>}>
          <nav aria-label="Channels">list</nav>
        </NavSlot>
        <StageHeaderSlot>
          <h1>general</h1>
        </StageHeaderSlot>
        <ContextSlot title="Members">
          <div role="complementary" aria-label="Members">
            members
          </div>
        </ContextSlot>
      </>,
    );
    expect(byRole(html, "navigation", "Channels")).not.toBeNull();
    expect(byRole(html, "heading", "Tokyo Crew")).not.toBeNull();
    expect(byRole(html, "heading", "general")).not.toBeNull();
    expect(byRole(html, "complementary", "Members")).not.toBeNull();
  });
});

describe("default switcher", () => {
  const items: SwitcherItem[] = [
    space("tokyo", "Tokyo Crew", { unread: 3, voiceLive: true }),
    space("istanbul", "\u015ei\u015fli"),
    { kind: "create", id: "create" },
    { kind: "join", id: "join" },
  ];

  it("renders one tab stop, the current Space and its facts", () => {
    const html = render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />);
    const current = byRole(html, "button", "Tokyo Crew");
    expect(current?.attrs["aria-current"]).toBe("page");
    expect(current?.attrs.tabindex).toBe("0");
    expect(byRole(html, "button", "\u015ei\u015fli")?.attrs.tabindex).toBe("-1");
    expect(hasPart(html, "switcher", "voice")).toBe(true);
    expect(hasPart(html, "switcher", "badge")).toBe(true);
    // The four items: two Spaces in the scroller, create and join pinned after it.
    expect(countRole(html, "button")).toBe(4);
    expect(html).toMatch(/<ul[^>]*data-part="list"[^>]*data-scroller=""/);
    expect(html).toMatch(/<ul[^>]*data-part="actions"/);
  });

  it("keeps user-written names in their own language", () => {
    const html = render(<SpaceSwitcher {...switcherProps(items, null)} />, "en");
    expect(html).toContain('lang="tr"');
  });

  it("shows skeleton items while loading and an alert with Retry on error", () => {
    const loading = render(<SpaceSwitcher {...switcherProps([], null, "loading")} />);
    expect(loading).toContain('data-kind="skeleton"');
    const failed = render(<SpaceSwitcher {...switcherProps([], null, "error")} />, "tr");
    expect(byRole(failed, "alert")).not.toBeNull();
    expect(byRole(failed, "button", "Yeniden dene")).not.toBeNull();
  });

  it("keeps every Space in the scroller and create and join pinned after it (no More)", () => {
    const html = render(<SpaceSwitcher {...switcherProps(items, "space:tokyo")} />);
    const list = /<ul[^>]*data-part="list"[^>]*>([\s\S]*?)<\/ul>/.exec(html)?.[1] ?? "";
    const actions = /<ul[^>]*data-part="actions"[^>]*>([\s\S]*?)<\/ul>/.exec(html)?.[1] ?? "";
    expect(list.match(/<li[^>]*data-kind="space"/g)?.length).toBe(2);
    expect(list).not.toContain('data-kind="create"');
    expect(actions).toContain('data-kind="create"');
    expect(actions).toContain('data-kind="join"');
    expect(html).not.toContain("data-overflow");
    expect(html).not.toContain('data-kind="more"');
  });
});

describe("Space peek and header defaults", () => {
  it("shows only reported facts", () => {
    const html = render(<SpacePeek item={space("tokyo", "Tokyo Crew")} anchor={null} />);
    expect(html).toContain("4 channels");
    expect(html).not.toContain("unread");
    const known = render(<SpacePeek item={space("tokyo", "Tokyo Crew", { unread: 0, voiceLive: true })} anchor={null} />, "tr");
    expect(known).toContain("0 okunmam\u0131\u015f");
    expect(known).toContain("Burada sestesin");
  });

  it("names the Space in a heading with its refresh state", () => {
    const html = render(
      <SpaceHeader space={{ id: "tokyo", name: "Tokyo Crew", code: "TCR" }} place={defaultSpacePlace("tokyo")} status="refreshing" />,
    );
    expect(byRole(html, "heading", "Tokyo Crew")).not.toBeNull();
    expect(byRole(html, "status", "refreshing")).not.toBeNull();
    const ready = render(
      <SpaceHeader space={{ id: "tokyo", name: "Tokyo Crew", code: "TCR" }} place={defaultSpacePlace("tokyo")} status="ready" />,
    );
    expect(hasPart(ready, "spinner", "root")).toBe(false);
  });

  it("states only the counts it is given, and offers a retry and the Space menu", () => {
    const header = { id: "tokyo", name: "Tokyo Crew", code: "TCR" };
    const place = defaultSpacePlace("tokyo");
    const bare = render(<SpaceHeader space={header} place={place} status="error" />);
    expect(hasPart(bare, "space-header", "facts")).toBe(false);
    expect(byRole(bare, "button", "Retry")).toBeNull();
    const facts = { syncing: null, members: 1, online: null, peers: null };
    const html = render(
      <SpaceHeader
        space={header}
        place={place}
        status="error"
        facts={facts}
        onRetry={() => undefined}
        menu={{ label: "Tokyo Crew menu", items: [{ id: "a", label: "Invite", onSelect: () => undefined }] }}
      />,
    );
    expect(html).toContain("1 member<");
    expect(html).not.toContain("online");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "button", "Tokyo Crew menu")).not.toBeNull();
    const tr = render(
      <SpaceHeader space={header} place={place} status="ready" facts={{ ...facts, members: 1200, online: 3 }} />,
      "tr",
    );
    expect(tr).toContain("1.200 \u00fcye \u00b7 3 \u00e7evrimi\u00e7i");
  });
});

describe("status pill", () => {
  it.each([
    ["ready", false, "Online. Open network activity"],
    ["starting", false, "Starting\u2026. Open network activity"],
    ["error", false, "Network error. Open network activity"],
    ["stopped", false, "Offline. Open network activity"],
    ["ready", true, "Storage limited. Open network activity"],
  ] as const)("names the %s network (storage degraded: %s)", (network, degraded, name) => {
    const html = render(<StatusPill network={network} storageDegraded={degraded} detail={false} />);
    expect(byRole(html, "button", name)).not.toBeNull();
  });

  it("reserves its longest state in a hidden sizer and hugs the current word, so a state change moves nothing", () => {
    const words = (html: string) => [...html.matchAll(/data-part="word"[^>]*>([^<]*)</g)].map((match) => match[1]);
    const current = (html: string) => /data-truncate="" aria-hidden="true" class="hub-has-scope hub-scope-status-pill hub-has-part hub-part-label"><span>([^<]*)</.exec(html)?.[1];
    const online = render(<StatusPill network="ready" storageDegraded={false} detail={false} />);
    const failed = render(<StatusPill network="error" storageDegraded={false} detail={false} />);
    const limited = render(<StatusPill network="ready" storageDegraded detail={false} />);
    expect(words(online)).toEqual(words(failed));
    expect(words(online)).toEqual(words(limited));
    expect(words(online)).toHaveLength(8);
    expect(words(online)).toContain("Device revoked");
    expect([current(online), current(failed), current(limited)]).toEqual(["Online", "Network error", "Storage limited"]);
  });

  it("states details only when the experience asks for them", () => {
    const html = render(<StatusPill network="ready" storageDegraded={false} detail={false} />);
    expect(hasPart(html, "status-pill", "detail")).toBe(false);
  });

  it("states the node id, then the jump with its encryption, else a call's connected paths", () => {
    const text = enShell.status;
    const participant = (link: ScopedVoiceParticipant["link"]) => ({ link }) as unknown as ScopedVoiceParticipant;
    const call = [
      participant({ state: "connected", path: "direct", initiator: true }),
      participant({ state: "connected", path: "relayed", initiator: false }),
      participant({ state: "connected", path: "unknown", initiator: false }),
      participant({ state: "dialing" }),
      participant(null),
    ];
    const travel = { arrivalKey: "space:ist", from: "TCR", to: "IST" };
    expect(statusDetails(text, { deviceId: "7f3a9c21e0", travel, call })).toEqual([
      { shown: "Node 7F3A\u00b79C21", spoken: "Node 7F3A\u00b79C21" },
      { shown: "Jumping TCR -> IST", spoken: "Jumping from TCR to IST" },
      { shown: "E2EE", spoken: "End-to-end encrypted" },
    ]);
    expect(statusDetails(text, { deviceId: null, travel: null, call }).map((part) => part.shown)).toEqual([
      "1 direct \u00b7 1 relay",
    ]);
    expect(statusDetails(text, { deviceId: null, travel: null, call: [participant(null)] })).toEqual([]);
  });

  it("speaks Turkish", () => {
    const html = render(<StatusPill network="ready" storageDegraded={false} detail={false} />, "tr");
    expect(byRole(html, "button", "\u00c7evrimi\u00e7i. A\u011f etkinli\u011fini a\u00e7")).not.toBeNull();
  });
});

describe("window controls", () => {
  it("renders the three caption buttons as tab stops with drawn glyphs", () => {
    const html = render(<WindowControls />);
    for (const name of ["Minimize", "Maximize", "Close"]) {
      const button = byRole(html, "button", name);
      expect(button?.attrs.tabindex).toBeUndefined();
      expect(button?.children.some((child) => child.attrs["data-part"] === "glyph")).toBe(true);
    }
    expect(html).toContain("<svg");
    const turkish = render(<WindowControls />, "tr");
    expect(byRole(turkish, "button", "Kapat")).not.toBeNull();
  });
});

describe("window strip outside the shell", () => {
  it("keeps the window movable and closable: drag backplate, wordmark, actions, three controls", () => {
    const html = render(<WindowChromeStrip actions={<button type="button" aria-label="Refresh status" />} />);
    expect(html).toContain('data-tauri-drag-region=""');
    expect(hasPart(html, "wordmark", "root")).toBe(true);
    expect(byRole(html, "button", "Refresh status")).not.toBeNull();
    for (const name of ["Minimize", "Maximize", "Close"]) expect(byRole(html, "button", name)).not.toBeNull();
  });

  it("frames the whole-window route error", async () => {
    const routes = [
      {
        path: "/",
        loader: () => {
          throw new Error("shell failed");
        },
        Component: () => null,
        errorElement: <RouteError />,
      },
    ];
    const handler = createStaticHandler(routes);
    const context = await handler.query(new Request("http://hub.test/"));
    if (context instanceof Response) throw new Error("unexpected response");
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <StaticRouterProvider router={createStaticRouter(handler.dataRoutes, context)} context={context} hydrate={false} />
      </I18nProvider>,
    );
    expect(hasPart(html, "shell", "window-strip")).toBe(true);
    for (const name of ["Minimize", "Maximize", "Close"]) expect(byRole(html, "button", name)).not.toBeNull();
    expect(byRole(html, "main")).not.toBeNull();
    expect(byRole(html, "button", "Reload this view")).not.toBeNull();
    expect(html).toContain("shell failed");
  });
});

describe("brand", () => {
  const drawerMetrics: ShellMetrics = {
    ...DEFAULT_OPT_INS,
    width: "compact",
    short: false,
    compactNav: true,
    drawer: true,
  };

  it("makes the wordmark the Home link when asked, the drawer toggle a sibling button", () => {
    const html = render(
      <ShellMetricsContext.Provider value={drawerMetrics}>
        <Brand homeFor="account-a" />
      </ShellMetricsContext.Provider>,
      "en",
      "/home",
    );
    const home = byRole(html, "link", "Home");
    expect(home?.attrs.href).toBe("/home");
    expect(home?.attrs["aria-current"]).toBe("page");
    expect(byRole(html, "button", "Open navigation")).not.toBeNull();
    const link = /<a [^>]*>[\s\S]*?<\/a>/.exec(html)?.[0] ?? "";
    expect(link).not.toContain("<button");
  });

  it("keeps the wordmark decorative otherwise", () => {
    const html = render(<Brand />);
    expect(countRole(html, "link")).toBe(0);
    expect(hasPart(html, "wordmark", "root")).toBe(true);
  });
});

describe("stage frame", () => {
  it("keeps the 9.2 order: stage header, notice, then the content", () => {
    const html = render(
      <StageFrame
        pathname="/home"
        headerHost={null}
        noticeHost={null}
        stageRef={createRef()}
        contentRef={createRef()}
        context={{ mode: "none", shown: false, toggle: () => undefined }}
      >
        <p>Routed view</p>
      </StageFrame>,
    );
    const header = html.indexOf('data-part="stage-header"');
    const notice = html.indexOf('data-part="notice"');
    const content = html.indexOf('data-part="stage-content"');
    expect(header).toBeGreaterThan(-1);
    expect(notice).toBeGreaterThan(header);
    expect(content).toBeGreaterThan(notice);
    expect(html).not.toContain("data-reserved");
    expect(byRole(html, "main")).not.toBeNull();
  });

  it("renders a notice slot's content in place without a shell", () => {
    const html = render(<StageNoticeSlot>Could not refresh</StageNoticeSlot>);
    expect(html).toBe("Could not refresh");
  });
  it("a presentation-only ContextSlot never renders without a real shell host", () => {
    expect(render(<ContextSlot title="Members" present={false}>Held rows</ContextSlot>)).toBe("");
    expect(render(<ContextSlot title="Members">Live rows</ContextSlot>)).toBe("Live rows");
  });
});

describe("context column docking", () => {
  it("opts Horizon's standard band into measured docking without changing default or narrow policy", () => {
    // At1060 the icon dock is52 (not the170 expanded dock at1440+).
    // lead76 + nav260 + gap12 + trail14 leaves698; Members290+gap12 leaves396.
    expect(shouldDockContext("standard", 698, false, 290, 12, 320, true)).toBe(true);
    expect(shouldDockContext("standard", 396, true, 290, 12, 320, true)).toBe(true);
    expect(shouldDockContext("standard", 698, false, 290, 12, 320)).toBe(false);
    expect(shouldDockContext("standard", 621, false, 290, 12, 320, true)).toBe(false);
    expect(shouldDockContext("standard", 319, true, 290, 12, 320, true)).toBe(false);
    // A resized640px aside physically cannot fit: preserve its genuine overlay.
    expect(shouldDockContext("standard", 698, false, 640, 12, 320, true)).toBe(false);
    for (const size of ["compact", "narrow"] as const) {
      expect(shouldDockContext(size, 2000, false, 290, 12, 320, true)).toBe(false);
    }
  });
  it("docks from 1440 px, never below 1280, and in between only while the stage keeps 640 px", () => {
    const min = STAGE_MIN_WITH_CONTEXT;
    expect(shouldDockContext("full", 500, false, 290, 12, min)).toBe(true);
    expect(shouldDockContext("standard", 2000, false, 290, 12, min)).toBe(false);
    // A 918 px stage would keep 616 px beside a 290 px column.
    expect(shouldDockContext("wide", 918, false, 290, 12, min)).toBe(false);
    expect(shouldDockContext("wide", 960, false, 290, 12, min)).toBe(true);
    // Docked, the measured stage already leaves the column out; a wide resize undocks.
    expect(shouldDockContext("wide", 660, true, 290, 12, min)).toBe(true);
    expect(shouldDockContext("wide", 336, true, 640, 12, min)).toBe(false);
  });

  it("docks Horizon's column through the wide band on its own 600 px floor, as the other looks dock", () => {
    // Horizon at 1280 px: its ornament track leaves a 918 px stage, 616 px beside the column (T66).
    expect(shouldDockContext("wide", 918, false, 290, 12, 600)).toBe(true);
    expect(shouldDockContext("wide", 616, true, 290, 12, 600)).toBe(true);
    expect(shouldDockContext("wide", 880, false, 290, 12, 600)).toBe(false);
    expect(shouldDockContext("standard", 2000, false, 290, 12, 600)).toBe(false);
  });
});

describe("shell route", () => {
  it("reports an unknown path as not found, never as Home", () => {
    expect(shellRouteOf("/home")).toBe("home");
    expect(shellRouteOf("/settings/voice")).toBe("settings");
    expect(shellRouteOf("/nope")).toBe("not-found");
    expect(shellRouteLabel("not-found", enShell)).toBe("Destination unavailable");
    expect(shellRouteLabel("not-found", trShell)).toBe(trShell.notFound.title);
    expect(shellRouteLabel("people", enShell)).toBe("People");
  });
});

describe("identity strip", () => {
  const profile: ProfileSnapshot = { displayName: "Deniz", about: null, status: null, hasAvatar: false, revision: 1 };

  it("shows the profile and a separate friend-code control, then only settings", () => {
    const html = render(<IdentityStrip accountId="account-a" profile={profile} online />);
    expect(hasPart(html, "identity-strip", "root")).toBe(true);
    expect(html).toContain('aria-label="Your account"');
    expect(html).toContain("This device");
    expect(html).not.toContain("Node 7F3A\u00b79C21");
    expect(hasPart(html, "identity-strip", "friend-code")).toBe(true);
    expect(byRole(html, "button", "Deniz. Edit profile")?.attrs["data-focus-origin"]).toBe("profile-trigger");
    // Presence is a dot on the avatar's own corner, and in words for assistive technology.
    expect(hasPart(html, "avatar", "presence")).toBe(true);
    expect(html).toContain(">Online<");
    // Mute and Deafen live in the voice panel only (owner 2026-09-28): the strip keeps Settings.
    expect(byRole(html, "button", "Mute")).toBeNull();
    expect(byRole(html, "button", "Deafen")).toBeNull();
    expect(byRole(html, "button", "Settings")).not.toBeNull();
  });

  it("asks to set up a profile before one exists, and claims no presence it does not know", () => {
    const html = render(<IdentityStrip accountId="account-a" profile={null} online={null} />, "tr");
    expect(html).toContain("Profilini olu\u015ftur");
    expect(hasPart(html, "avatar", "presence")).toBe(false);
    expect(hasPart(html, "identity-strip", "node")).toBe(false);
  });
});

describe("system navigation", () => {
  it("gives People a contact-card glyph distinct from the channel Members glyph", () => {
    for (const locale of ["en", "tr"] as const) {
      const html = render(<SystemNav accountId="account-a" />, locale, "/people");
      const people = byRole(html, "link", locale === "en" ? "People" : "Ki\u015filer");
      expect(people).not.toBeNull();
      const markup = JSON.stringify(people, (key, value: unknown) => key === "parent" ? undefined : value);
      expect(markup).toContain("lucide-contact-round");
      expect(markup).not.toContain("lucide-users-round");
    }
  });

  it("marks the current destination and ends with the Settings gear", () => {
    const html = render(<SystemNav accountId="account-a" />, "en", "/people");
    expect(byRole(html, "navigation", "Hub")).not.toBeNull();
    expect(byRole(html, "link", "People")?.attrs["aria-current"]).toBe("page");
    expect(byRole(html, "link", "Home")?.attrs["aria-current"]).toBeUndefined();
    expect(byRole(html, "link", "Settings")?.attrs.href).toBe("/settings/appearance");
    expect(html).toContain('data-destination="spaces"');
  });

  it("counts incoming direct messages past each read mark as unread", () => {
    const message = (direction: "incoming" | "outgoing", archiveSeq: string) => ({ direction, archiveSeq });
    const entries = {
      aiko: { readThroughSeq: "9", messages: [message("incoming", "9"), message("incoming", "10"), message("outgoing", "11")] },
      emre: { readThroughSeq: null, messages: [message("incoming", "1"), message("incoming", "2")] },
    } as unknown as Parameters<typeof unreadDirectMessages>[0];
    expect(unreadDirectMessages(entries)).toBe(3);
    expect(unreadDirectMessages({})).toBe(0);
  });

  it("keeps Settings current on every section", () => {
    const html = render(<SystemNav accountId="account-a" />, "tr", "/settings/voice");
    expect(byRole(html, "link", "Ayarlar")?.attrs["aria-current"]).toBe("page");
    expect(isPressed(html, "Ayarlar")).toBe(false);
  });
});
