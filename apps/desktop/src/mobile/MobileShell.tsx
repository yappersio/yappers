import { Activity, ArrowLeft, Home, Menu, MessageCircle, MoreHorizontal, Settings, UserRound, Users, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router";
import type { AppSnapshot, ProfileSnapshot } from "../bridge/backend";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { buildMessagesClassicRoute, buildSettingsRoute, buildSpaceChannelRoute, productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { ContextColumnContext, DEFAULT_OPT_INS, RegionHostsContext, ScenePlacementContext, ShellDrawerContext, ShellMetricsContext, useContextColumnSuspended, useSlotLabel, type RegionHosts } from "../app/shell/RegionSlots";
import { mountHost } from "../app/shell/NavColumn";
import { NavFooter } from "../app/shell/NavFooter";
import { VoiceChip } from "../app/shell/VoiceChip";
import { DmCallChip } from "../features/messages/calls/DmCallChip";
import { useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../i18n/I18nProvider";
import { SwitcherHost, useSwitcherItems } from "../app/shell/SwitcherHost";
import { MobileDock } from "./MobileDock";
import { MobileSpaces } from "./MobileSpaces";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useMobileCopy } from "./mobileCopy";
import { useMobileDrawer } from "./useMobileDrawer";
import { useMobileRouteHistory } from "./useMobileLayer";
import "./mobileShell.css";
import { MobileThemeChrome } from "./MobileThemeChrome";
import { MobileVoiceContext } from "./MobileVoiceBar";
import { MobileHeaderSearchContext, type MobileHeaderSearchState } from "./MobileHeaderSearch";

function createHosts(): RegionHosts {
  return Object.fromEntries(["navHeader", "nav", "stageHeader", "stageNotice", "context", "mobileActions", "mobileSearch", "mobilePrimary"].map((key) => {
    const host = document.createElement("div");
    host.dataset.mobileHost = key;
    return [key, host];
  })) as unknown as RegionHosts;
}

/** A platform shell around the same feature routes, query owners and region slots as desktop. */
export function MobileShell({ accountId, profile, backend, spaces, listStatus }: {
  accountId: string; profile: ProfileSnapshot | null; backend: AppSnapshot["backend"];
  spaces: readonly ScopedSpaceSummary[]; listStatus: "ready" | "loading" | "error";
}) {
  const { messages } = useI18n();
  const copy = useMobileCopy();
  const location = useLocation();
  const navigate = useNavigate();
  const [hosts] = useState(createHosts);
  const [headerSearch, setHeaderSearch] = useState<MobileHeaderSearchState | null>(null);
  const searchControl = useMemo(() => ({ register(state: MobileHeaderSearchState) {
    setHeaderSearch(state);
    return () => setHeaderSearch((current) => current === state ? null : current);
  } }), []);
  const suspended = useContextColumnSuspended();
  const contextLabel = useSlotLabel("context");
  const navLabel = useSlotLabel("nav");
  const [featureTitle, setFeatureTitle] = useState<{ text: string; lang?: string } | null>(null);
  const [primaryVisible, setPrimaryVisible] = useState(false);
  const drawer = useMobileDrawer();
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const stage = useRef<HTMLDivElement>(null);
  const navHeader = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const placement = useMemo(() => ({ stage, navHeader, nav }), []);
  const metrics = useMemo(() => ({ ...DEFAULT_OPT_INS, switcherOrientation: "vertical" as const, width: "narrow" as const, short: false, compactNav: true, drawer: true }), []);
  const switcher = useSwitcherItems({ accountId, spaces, listStatus });
  const voiceOwner = useMemo(() => ({ accountId, spaces }), [accountId, spaces]);
  const path = location.pathname;
  const dmOpen = /^\/messages\/classic\/[^/]+$/u.test(path);
  const channelOpen = path.includes("/channels/") || dmOpen;
  const messagesList = path === "/messages" || path === "/messages/classic";
  const homeOpen = path === productRoutePaths.home;
  const youOpen = path === "/you";
  const spacesList = path === productRoutePaths.spaces;
  const settingsIndex = path === productRoutePaths.settings;
  const page = path.startsWith("/settings") || path.startsWith("/devices") || path.startsWith("/people");
  const featureTitleVisible = channelOpen || page || (path.startsWith("/messages/") && !messagesList);
  const title = path.startsWith("/messages") ? messages.shell.routes.messages
    : path.startsWith("/settings") ? messages.shell.routes.settings
    : path.startsWith("/activity") ? messages.shell.routes.activity
    : path.startsWith("/devices") ? messages.shell.routes.devices
    : path.startsWith("/people") ? messages.shell.routes.people : navLabel ?? messages.shell.routes.home;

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
    const host = hosts.mobilePrimary;
    if (!host) return;
    // A cached Space scene keeps its portal children mounted while Activity hides them.
    const read = () => setPrimaryVisible(Array.from(host.children).some(child => {
      const style = getComputedStyle(child);
      return style.display !== "none" && style.visibility !== "hidden";
    }));
    read();
    const observer = new MutationObserver(read);
    observer.observe(host, { childList: true, subtree: true, attributes: true, attributeFilter: ["style", "hidden", "inert"] });
    return () => observer.disconnect();
  }, [hosts]);
  useLayoutEffect(() => {
    if (messagesList && list.current) list.current.append(hosts.navHeader, hosts.nav);
    else {
      navHeader.current?.append(hosts.navHeader);
      nav.current?.append(hosts.nav);
    }
  }, [hosts, messagesList, path]);

  useLayoutEffect(() => {
    if (!featureTitleVisible) {
      setFeatureTitle(null);
      return;
    }
    // StageHeaderSlot has no semantic label registration yet. Read only the
    // feature's explicit title anatomy, never its status, tools or chart text.
    const readTitle = () => {
      const heading = hosts.stageHeader.querySelector<HTMLElement>(
        '[data-scope="channel-header"][data-part="title"], [data-scope="messages-header"][data-part="title"], [data-scope="voice-stage"][data-part="title"], [data-scope="devices-header"][data-part="title"], [data-scope="people-stage"][data-part="title"], .mobile-page-title',
      );
      const text = heading?.textContent?.trim();
      const lang = heading?.getAttribute("lang") ?? heading?.querySelector("[lang]")?.getAttribute("lang") ?? undefined;
      setFeatureTitle(previous => text
        ? previous?.text === text && previous.lang === lang ? previous : { text, lang }
        : previous === null ? previous : null);
    };
    readTitle();
    const observer = new MutationObserver(readTitle);
    observer.observe(hosts.stageHeader, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["lang"] });
    return () => observer.disconnect();
  }, [hosts, featureTitleVisible, path]);

  function back() {
    if (Number(document.documentElement.dataset.mobileHistoryDepth ?? 0) > 0) window.history.back();
    else go(path.startsWith("/settings") ? "/you" : productRoutePaths.home);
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
    { id: "you", path: "/you", label: copy.you, Icon: UserRound },
  ];

  return <ShellMetricsContext.Provider value={metrics}>
    <ShellDrawerContext.Provider value={{ open: drawer.side === "left", setOpen: (open, focus) => {
      if (open && focus === "voice" && voiceChannel) go(buildSpaceChannelRoute(voiceChannel.spaceId, voiceChannel.channelId));
      else drawer.setSide(open ? "left" : null);
    } }}>
    <ContextColumnContext.Provider value={context}>
    <RegionHostsContext.Provider value={hosts}>
    <MobileHeaderSearchContext.Provider value={searchControl}>
    <ScenePlacementContext.Provider value={placement}>
    <MobileVoiceContext.Provider value={voiceOwner}>
      <div data-platform="mobile" data-mobile-shell="" data-channel={channelOpen ? "open" : "none"}
        data-page={page ? "open" : undefined} data-list={messagesList ? "messages" : spacesList ? "spaces" : undefined}
        data-drawer={drawer.side ?? "closed"} data-scope="shell" data-part="root"
        className="mobile-shell hub-scope-shell hub-part-root" {...drawer.gestureProps}>
        <div className="mobile-main" inert={drawer.side !== null || undefined}>
          <header className="mobile-header" data-search={headerSearch?.open ? "open" : "closed"}>
            <MobileThemeChrome />
            <HubIconButton label={page || dmOpen || headerSearch?.open ? copy.back : copy.menu} icon={page || dmOpen || headerSearch?.open ? <ArrowLeft size={24} /> : <Menu size={24} />}
              data-mobile-action={page || dmOpen || headerSearch?.open ? "back" : "left"} onClick={headerSearch?.open ? headerSearch.close : dmOpen ? () => go(buildMessagesClassicRoute(null)) : page ? back : () => drawer.setSide("left")} />
            <div className="mobile-header-title hub-scope-shell hub-part-stage-header">
              <div ref={mountHost(hosts.stageHeader)} className="mobile-route-header" hidden />
              <div ref={mountHost(hosts.mobilePrimary ?? null)} className="mobile-header-primary" hidden={!primaryVisible} />
              <span className="mobile-title-fallback" hidden={primaryVisible} lang={featureTitleVisible ? featureTitle?.lang : undefined} dir="auto">{featureTitleVisible && featureTitle ? featureTitle.text : youOpen ? copy.you : spacesList ? messages.shell.routes.spaces : settingsIndex ? messages.settings.routeTitle : homeOpen ? messages.shell.routes.home : title}</span>
            </div>
            <div ref={mountHost(hosts.mobileSearch ?? null)} className="mobile-header-search" hidden={headerSearch === null} />
            {!headerSearch?.open && (homeOpen ? <HubIconButton label={messages.people.title} icon={<Users size={24} />} onClick={() => go(productRoutePaths.people)} />
              : !page && !spacesList && !youOpen && contextLabel !== null && !suspended ? <HubIconButton label={dmOpen ? copy.more : copy.members} icon={dmOpen ? <MoreHorizontal size={24} /> : <Users size={24} />}
              data-mobile-action="right" onClick={() => drawer.setSide("right")} />
              : !page ? <HubIconButton label={messages.shell.routes.settings} icon={<Settings size={22} />} onClick={() => go(productRoutePaths.settings)} /> : <span className="mobile-header-action-space" aria-hidden="true" />)}
          </header>
          <div ref={mountHost(hosts.stageNotice)} className="mobile-notice" />
          <main className="hub-scope-shell hub-part-stage mobile-stage" data-scope="shell" data-part="stage" data-region="stage">
            {messagesList && <div ref={list} className="mobile-main-list" />}
            {spacesList && <SwitcherHost accountId={accountId} data={switcher} render={(props) => <MobileSpaces {...props} />} />}
            <div ref={stage} data-scope="shell" data-part="stage-content" className="product-view hub-scope-shell hub-part-stage-content mobile-stage-content">
              <Outlet />
            </div>
          </main>
          {!channelOpen && <div className="mobile-call-bar"><VoiceChip accountId={accountId} spaces={spaces} /><DmCallChip /></div>}
          {!channelOpen && !page && <nav className="mobile-tabs" aria-label={messages.shell.regions.sysnav}>
            {controls.map(({ id, path: destination, label, Icon }) => <button key={id} type="button" data-mobile-tab={id}
              aria-current={(id === "home" ? homeOpen || path.startsWith(productRoutePaths.spaces) : path.startsWith(destination)) ? "page" : undefined} onClick={() => go(destination)}>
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
            <SwitcherHost accountId={accountId} data={switcher} render={props => <MobileDock {...props} />} />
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
    </MobileHeaderSearchContext.Provider>
    </RegionHostsContext.Provider>
    </ContextColumnContext.Provider>
    </ShellDrawerContext.Provider>
  </ShellMetricsContext.Provider>;
}
