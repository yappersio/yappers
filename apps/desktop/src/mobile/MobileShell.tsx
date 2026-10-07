import { Activity, ArrowLeft, Home, Menu, MessageCircle, Settings, UserRound, Users, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router";
import type { AppSnapshot, ProfileSnapshot } from "../bridge/backend";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { buildMessagesClassicRoute, buildSettingsRoute, buildSpaceChannelRoute, buildSpaceRoute, productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { ContextColumnContext, DEFAULT_OPT_INS, RegionHostsContext, ScenePlacementContext, ShellDrawerContext, ShellMetricsContext, useContextColumnSuspended, useSlotLabel, type RegionHosts } from "../app/shell/RegionSlots";
import { mountHost } from "../app/shell/NavColumn";
import { NavFooter } from "../app/shell/NavFooter";
import { VoiceChip } from "../app/shell/VoiceChip";
import { DmCallChip } from "../features/messages/calls/DmCallChip";
import { useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useMobileCopy } from "./mobileCopy";
import { useMobileDrawer } from "./useMobileDrawer";
import { useMobileRouteHistory } from "./useMobileLayer";
import "./mobileShell.css";
import { MobileVoiceContext } from "./MobileVoiceBar";

function createHosts(): RegionHosts {
  return Object.fromEntries(["navHeader", "nav", "stageHeader", "stageNotice", "context", "mobileActions"].map((key) => {
    const host = document.createElement("div");
    host.dataset.mobileHost = key;
    return [key, host];
  })) as unknown as RegionHosts;
}

/** A platform shell around the same feature routes, query owners and region slots as desktop. */
export function MobileShell({ accountId, profile, backend, spaces }: {
  accountId: string; profile: ProfileSnapshot | null; backend: AppSnapshot["backend"];
  spaces: readonly ScopedSpaceSummary[]; listStatus: "ready" | "loading" | "error";
}) {
  const { messages } = useI18n();
  const copy = useMobileCopy();
  const location = useLocation();
  const navigate = useNavigate();
  const [hosts] = useState(createHosts);
  const suspended = useContextColumnSuspended();
  const contextLabel = useSlotLabel("context");
  const navLabel = useSlotLabel("nav");
  const drawer = useMobileDrawer();
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const stage = useRef<HTMLDivElement>(null);
  const navHeader = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const placement = useMemo(() => ({ stage, navHeader, nav }), []);
  const metrics = useMemo(() => ({ ...DEFAULT_OPT_INS, width: "narrow" as const, short: false, compactNav: true, drawer: true }), []);
  const voiceOwner = useMemo(() => ({ accountId, spaces }), [accountId, spaces]);
  const path = location.pathname;
  const channelOpen = path.includes("/channels/") || /^\/messages\/classic\/[^/]+$/u.test(path);
  const messagesList = path === "/messages" || path === "/messages/classic";
  const page = path.startsWith("/settings") || path.startsWith("/devices") || path.startsWith("/people");
  const spaceId = /^\/spaces\/([^/]+)/u.exec(path)?.[1] ?? null;
  const title = navLabel ?? (path.startsWith("/messages") ? messages.shell.routes.messages
    : path.startsWith("/settings") ? messages.shell.routes.settings
    : path.startsWith("/activity") ? messages.shell.routes.activity
    : path.startsWith("/devices") ? messages.shell.routes.devices
    : path.startsWith("/people") ? messages.shell.routes.people : messages.shell.routes.home);

  function go(destination: string) {
    drawer.setSide(null);
    void navigate(destination, { state: productLocationState(accountId) });
  }
  useMobileRouteHistory(path, (destination) => {
    drawer.setSide(null);
    void navigate(destination, { replace: true, state: productLocationState(accountId) });
  });
  useEffect(() => { drawer.setSide(null); }, [path]);
  useLayoutEffect(() => {
    if (messagesList && list.current) list.current.append(hosts.navHeader, hosts.nav);
    else {
      navHeader.current?.append(hosts.navHeader);
      nav.current?.append(hosts.nav);
    }
  }, [hosts, messagesList, path]);

  function back() {
    if (Number(document.documentElement.dataset.mobileHistoryDepth ?? 0) > 0) window.history.back();
    else go(productRoutePaths.home);
  }

  const context = {
    mode: contextLabel === null ? "none" as const : "overlay" as const,
    shown: drawer.side === "right" && !suspended, suspended,
    reveal: () => drawer.setSide("right"), hide: () => drawer.setSide(null),
  };
  const controls = [
    { id: "home", path: productRoutePaths.home, label: messages.shell.routes.home, Icon: Home },
    { id: "messages", path: buildMessagesClassicRoute(null), label: messages.shell.routes.messages, Icon: MessageCircle },
    { id: "activity", path: productRoutePaths.activity, label: messages.shell.routes.activity, Icon: Activity },
    { id: "you", path: buildSettingsRoute("profile"), label: copy.you, Icon: UserRound },
  ];

  return <ShellMetricsContext.Provider value={metrics}>
    <ShellDrawerContext.Provider value={{ open: drawer.side === "left", setOpen: (open, focus) => {
      if (open && focus === "voice" && voiceChannel) go(buildSpaceChannelRoute(voiceChannel.spaceId, voiceChannel.channelId));
      else drawer.setSide(open ? "left" : null);
    } }}>
    <ContextColumnContext.Provider value={context}>
    <RegionHostsContext.Provider value={hosts}>
    <ScenePlacementContext.Provider value={placement}>
    <MobileVoiceContext.Provider value={voiceOwner}>
      <div data-platform="mobile" data-mobile-shell="" data-channel={channelOpen ? "open" : "none"}
        data-page={page ? "open" : undefined} data-list={messagesList ? "messages" : undefined}
        data-drawer={drawer.side ?? "closed"} data-scope="shell" data-part="root"
        className="mobile-shell hub-scope-shell hub-part-root" {...drawer.gestureProps}>
        <div className="mobile-main" inert={drawer.side !== null || undefined}>
          <header className="mobile-header">
            <HubIconButton label={page ? copy.back : copy.menu} icon={page ? <ArrowLeft size={24} /> : <Menu size={24} />}
              data-mobile-action={page ? "back" : "left"} onClick={page ? back : () => drawer.setSide("left")} />
            <div className="mobile-header-title hub-scope-shell hub-part-stage-header">
              <div ref={mountHost(hosts.stageHeader)} className="hub-scope-shell hub-part-stage-header-host mobile-route-header" />
              <span className="mobile-title-fallback">{title}</span>
            </div>
            {contextLabel !== null && !suspended ? <HubIconButton label={copy.members} icon={<Users size={24} />}
              data-mobile-action="right" onClick={() => drawer.setSide("right")} />
              : <HubIconButton label={messages.shell.routes.settings} icon={<Settings size={22} />} onClick={() => go(buildSettingsRoute("profile"))} />}
          </header>
          <div ref={mountHost(hosts.stageNotice)} className="mobile-notice" />
          <main className="hub-scope-shell hub-part-stage mobile-stage" data-scope="shell" data-part="stage" data-region="stage">
            {messagesList && <div ref={list} className="mobile-main-list" />}
            <div ref={stage} data-scope="shell" data-part="stage-content" className="product-view hub-scope-shell hub-part-stage-content mobile-stage-content">
              <Outlet />
            </div>
          </main>
          {!channelOpen && <div className="mobile-call-bar"><VoiceChip accountId={accountId} spaces={spaces} /><DmCallChip /></div>}
          {!channelOpen && !page && <nav className="mobile-tabs" aria-label={messages.shell.regions.sysnav}>
            {controls.map(({ id, path: destination, label, Icon }) => <button key={id} type="button" data-mobile-tab={id}
              aria-current={path.startsWith(destination) ? "page" : undefined} onClick={() => go(destination)}>
              <Icon size={23} aria-hidden="true" /><span>{label}</span>
            </button>)}
          </nav>}
        </div>
        <div ref={drawer.scrimRef} className="mobile-drawer-scrim" aria-hidden="true" onClick={() => drawer.setSide(null)} />
        <div ref={drawer.leftRef} className="mobile-drawer mobile-drawer-left" data-side="left" inert={drawer.side !== "left" || undefined}
          role="dialog" aria-modal={drawer.side === "left" || undefined} aria-label={copy.menu}>
          <nav className="mobile-dock" aria-label={messages.shell.regions.switcher}>
            <HubIconButton label={messages.shell.routes.home} icon={<Home size={24} />} onClick={() => go(productRoutePaths.home)} />
            <HubIconButton label={messages.shell.routes.messages} icon={<MessageCircle size={24} />} onClick={() => go(buildMessagesClassicRoute(null))} />
            <span className="mobile-dock-rule" />
            {spaces.map((space) => <button key={space.spaceId} type="button" className="mobile-dock-space"
              aria-label={space.name} aria-current={spaceId === space.spaceId ? "page" : undefined} onClick={() => go(buildSpaceRoute(space.spaceId))}>
              <HubAvatar seed={space.spaceId} name={space.name} size="large" standalone={false} />
            </button>)}
            <HubIconButton label={messages.shell.routes.spaces} icon={<Users size={24} />} onClick={() => go(productRoutePaths.spaces)} />
          </nav>
          <section className="mobile-nav">
            <div className="mobile-drawer-heading"><span>{navLabel ?? copy.menu}</span><HubIconButton label={copy.close} icon={<X size={22} />} onClick={() => drawer.setSide(null)} /></div>
            <div ref={navHeader} className="hub-scope-shell hub-part-nav-header-host" />
            <div ref={nav} className="mobile-nav-body hub-scope-shell hub-part-nav-content-host" />
            {!navLabel && <div className="mobile-nav-fallback">{controls.map(({ id, path: destination, label, Icon }) => <button key={id} type="button" onClick={() => go(destination)}><Icon size={22} />{label}</button>)}</div>}
            <div className="mobile-nav-footer"><NavFooter accountId={accountId} profile={profile} spaces={spaces} /></div>
          </section>
        </div>
        <div ref={drawer.rightRef} className="mobile-drawer mobile-drawer-right" data-side="right" inert={drawer.side !== "right" || undefined}
          role="dialog" aria-modal={drawer.side === "right" || undefined} aria-label={contextLabel ?? copy.members}>
          <div className="mobile-drawer-heading"><span>{contextLabel ?? copy.members}</span><HubIconButton label={copy.close} icon={<X size={22} />} onClick={() => drawer.setSide(null)} /></div>
          <div ref={mountHost(hosts.mobileActions ?? null)} className="mobile-context-tools" />
          <div ref={mountHost(hosts.context)} className="mobile-context-body hub-scope-shell hub-part-context-content" />
        </div>
      </div>
    </MobileVoiceContext.Provider>
    </ScenePlacementContext.Provider>
    </RegionHostsContext.Provider>
    </ContextColumnContext.Provider>
    </ShellDrawerContext.Provider>
  </ShellMetricsContext.Provider>;
}
