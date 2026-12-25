import { useDecor, useOptionalDecor } from "../shared/theme/decorSlots";
import { MobileInboxBell } from "../app/notifications/InboxCentre";

import { useChatPreferences, setChatMode } from "../features/groups/chatPreferences";
import { ArrowLeft, Building2, House, Menu, MessageCircle, MoreHorizontal, Settings, Users } from "lucide-react";
import { CloseIcon } from "../shared/ui/icons/HubIcons";

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import type { AppSnapshot, ProfileSnapshot } from "../bridge/backend";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { buildMessagesClassicRoute, buildSpaceChannelRoute, productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { ContextColumnContext, DEFAULT_OPT_INS, RegionHostsContext, ScenePlacementContext, ShellDrawerContext, ShellMetricsContext, useContextColumnSuspended, useSlotLabel, useSlotUserText, type RegionHosts, type ShellDrawer } from "../app/shell/RegionSlots";
import { mountHost } from "../app/shell/NavColumn";
import { NavFooter } from "../app/shell/NavFooter";
import { useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../i18n/I18nProvider";
import { SwitcherHost, useSwitcherItems } from "../app/shell/SwitcherHost";
import { useFirstRunPulse } from "../features/onboarding/firstSpace/useFirstRun";
import { MobileDock } from "./MobileDock";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useMobileCopy } from "./mobileCopy";
import { setMobileDrawerEdges } from "./nativeMetrics";
import { useMobileDrawer } from "./useMobileDrawer";
import { useMobileRouteHistory } from "./useMobileLayer";
import "./mobileShell.css";
import "./MobileGeometry.css";
import "./MobileList.css";
import "./MobileTitles.css";
import "./MobileThreads.css";
import { MobileThemeChrome } from "./MobileThemeChrome";
import { MobileVoiceBar } from "./MobileVoiceBar";
import { MobileHeaderSearchContext, type MobileHeaderSearchState } from "./MobileHeaderSearch";
import { MobileNavigation } from "./MobileNavigation";
import type { MobileDestination } from "../shared/theme/mobileKit";
import { MobileRouteDeck } from "./MobileRouteDeck";
import { useSwitcherPrefetch } from "../app/shell/switcherPrefetch";
import { MobileHeaderBackContext } from "./MobileHeaderBack";
import { MobileTabContext, type MobileTab } from "./MobileTabHeader";
import { homePlace, placeOfSpace, spaceIdOfPath } from "../app/shell/spaceTravel";
import { useMobileKit, useMobileSlot } from "../shared/theme/mobileKit";
import { UnusedDevicesStrip } from "../app/shell/UnusedDevicesStrip";
import { withUserText } from "../shared/ui/primitive/withUserText";
import { trackMorphPresses } from "../shared/ui/motion/morphOrigin";
import { PerfTourHost } from "../features/perfDiagnostics/PerfTourHost";
import { DownloadsWindow } from "../features/downloads/DownloadsWindow";
import { MobileSyncStatusLogo } from "./MobileSyncStatusLogo";
import { ConnectivityNotice } from "../app/shell/ConnectivityNotice";
import { RoutedPushBanner } from "./RoutedPushBanner";

function createHosts(): RegionHosts {
  return Object.fromEntries(["navHeader", "nav", "stageHeader", "stageNotice", "context", "mobileActions", "mobileSearch", "mobilePrimary", "mobileCover", "mobileTools"].map((key) => {
    const host = document.createElement("div");
    host.dataset.mobileHost = key;
    return [key, host];
  })) as unknown as RegionHosts;
}

/** A platform shell around the same feature routes, query owners and region slots as desktop. */
export function MobileShell({ accountId, profile, spaces, listStatus }: {
  accountId: string; profile: ProfileSnapshot | null; backend: AppSnapshot["backend"];
  spaces: readonly ScopedSpaceSummary[]; listStatus: "ready" | "loading" | "error";
}) {
  const { messages } = useI18n();
  useEffect(() => trackMorphPresses(document), []);
  const lite = useChatPreferences(accountId).mode === "lite";
  const copy = useMobileCopy();
  const location = useLocation();
  const navigate = useNavigate();
  const [hosts] = useState(createHosts);
  const [headerSearch, setHeaderSearch] = useState<MobileHeaderSearchState | null>(null);
  const [headerBack, setHeaderBack] = useState<(() => void) | null>(null);
  const backControl = useMemo(() => ({ register(action: () => void) {
    setHeaderBack(() => action);
    return () => setHeaderBack(current => current === action ? null : current);
  } }), []);
  const searchControl = useMemo(() => ({ register(state: MobileHeaderSearchState) {
    setHeaderSearch(state);
    return () => setHeaderSearch((current) => current === state ? null : current);
  } }), []);
  const suspended = useContextColumnSuspended();
  const contextLabel = useSlotLabel("context");
  const contextName = useSlotUserText("context");
  const navLabel = useSlotLabel("nav");
  const [featureTitle, setFeatureTitle] = useState<{ text: string; lang?: string; userText: boolean } | null>(null);
  const [primaryVisible, setPrimaryVisible] = useState(false);
  const path = location.pathname;
  const root = useRef<HTMLDivElement>(null);
  const Shader = useOptionalDecor("ShaderLayer");
  const dmOpen = /^\/messages\/(classic|groups)\/[^/]+$/u.test(path);
  const channelOpen = path.includes("/channels/") || dmOpen;
  const drawerRoute = /^\/spaces\/[^/]+\/channels\/[^/]+$/u.test(path) || dmOpen;
  const drawer = useMobileDrawer(drawerRoute);
  // A conversation is a page over the Messages list: its left edge is Back, like its header's button.
  useLayoutEffect(()=>{setMobileDrawerEdges(drawerRoute&&!dmOpen,drawerRoute);return()=>setMobileDrawerEdges(false,false);},[accountId,path,drawerRoute,dmOpen]);
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const stage = useRef<HTMLDivElement>(null);
  const navHeader = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const placement = useMemo(() => ({ stage, navHeader, nav }), []);
  const metrics = useMemo(() => ({ ...DEFAULT_OPT_INS, switcherOrientation: "vertical" as const, width: "narrow" as const, short: false, compactNav: true, drawer: true }), []);
  const switcher = useSwitcherItems({ accountId, spaces, listStatus });
  const firstRunSpaces = useFirstRunPulse("spaces", accountId);
  const firstRunFriends = useFirstRunPulse("friends", accountId);
  useSwitcherPrefetch(accountId, listStatus === "ready" ? spaces : null);
  const BuildingsProvider = useDecor("SpaceBuildingsProvider");
  const messagesList = path === "/messages" || path === "/messages/classic";
  const homeOpen = path === productRoutePaths.home;
  const spacesList = path === productRoutePaths.spaces;
  const peopleRoot = path === productRoutePaths.people;
  const settingsRoot = path === productRoutePaths.settings;
  // m56: the inbox bell belongs to the main tabs, never to Settings or its Profile page.
  const inSettings = settingsRoot || path.startsWith(`${productRoutePaths.settings}/`);
  // The five tabs' own roots (Telegram-like): no Back, the bottom navigation shown, the logo leading the app bar,
  // then the tab's left-aligned title and its own search and "+" (MobileTabHeader), the same bar on every tab.
  const tab: MobileTab | null = messagesList ? "messages" : homeOpen ? "home" : spacesList ? "spaces" : peopleRoot ? "people" : settingsRoot ? "settings" : null;
  const tabRoot = tab !== null;
  // The kit owns where its world belongs; feature content keeps its own reading surfaces.
  const kit = useMobileKit();
  const Backdrop = useMobileSlot("MobileBackdrop");
  const backdrop = Backdrop !== null && (kit.backdrop === "stage" || homeOpen || spacesList);
  // Once shown, the backdrop stays mounted and fades in and out with its pages, so coming back to
  // Home or the Spaces list never paints the picture again from cold (a late fade of the light).
  const [backdropKept, setBackdropKept] = useState(backdrop);
  if (backdrop && !backdropKept) setBackdropKept(true);
  const stageSpace = spaceIdOfPath(path);
  // Pushed pages: Back on the left, no bottom navigation. Activity (a Settings row) is a page.
  const page = (path.startsWith("/settings") && !settingsRoot) || path.startsWith("/devices") || (path.startsWith("/people") && !peopleRoot)
    || path.startsWith("/activity");
  const featureTitleVisible = channelOpen || page || (path.startsWith("/messages/") && !messagesList);
  const title = path.startsWith("/messages") ? messages.shell.routes.messages
    : path.startsWith("/settings") ? messages.shell.routes.settings
    : path.startsWith("/activity") ? messages.shell.routes.activity
    : path.startsWith("/devices") ? messages.shell.routes.devices
    : path.startsWith("/people") ? messages.shell.routes.people : navLabel ?? messages.shell.routes.home;

  function go(destination: string) {
    if (destination.startsWith("/spaces") && lite) setChatMode(accountId, "spaces");
    drawer.setSide(null);
    void navigate(destination, { state: productLocationState(accountId) });
  }
  useMobileRouteHistory(path, (destination) => {
    drawer.setSide(null);
    void navigate(destination, { replace: true, state: productLocationState(accountId) });
  });
  // A route may arrive with its drawer open (the voice view's Back lands on the channel list).
  const arrivalDrawer = (location.state as { drawer?: unknown } | null)?.drawer === "left" ? "left" : null;
  useEffect(() => { drawer.setSide(arrivalDrawer); }, [accountId, path]);
  // A view that takes the page (a call being started from the details drawer, #8) closes that drawer.
  useEffect(() => { if (suspended && drawer.side === "right") drawer.setSide(null); }, [suspended]);
  useLayoutEffect(() => {
    const host = hosts.mobilePrimary;
    if (!host) return;
    // A cached Space scene keeps its portal children mounted while Activity hides them.
    const read = () => setPrimaryVisible(Array.from(host.querySelectorAll(':scope > :not([data-mobile-retained-region]), :scope > [data-mobile-retained-region] > *')).some(child => {
      const style = getComputedStyle(child);
      return style.display !== "none" && style.visibility !== "hidden";
    }));
    read();
    const observer = new MutationObserver(read);
    observer.observe(host, { childList: true, subtree: true, attributes: true, attributeFilter: ["style", "hidden", "inert"] });
    return () => observer.disconnect();
  }, [hosts]);
  useLayoutEffect(() => {
    if (messagesList && list.current) {
      list.current.append(hosts.navHeader, hosts.nav);
      list.current.scrollTop = listScroll.current;
    }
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
      // A channel's or a person's name keeps its exact case in the header too, whatever the look's casing.
      const userText = heading?.hasAttribute("data-user-text") === true;
      setFeatureTitle(previous => text
        ? previous?.text === text && previous.lang === lang && previous.userText === userText ? previous : { text, lang, userText }
        : previous === null ? previous : null);
    };
    readTitle();
    const observer = new MutationObserver(readTitle);
    observer.observe(hosts.stageHeader, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["lang", "data-user-text"] });
    return () => observer.disconnect();
  }, [hosts, featureTitleVisible, path]);

  function back() {
    if (Number(document.documentElement.dataset.mobileHistoryDepth ?? 0) > 0) window.history.back();
    else go(path.startsWith("/activity") || path.startsWith("/settings") || path.startsWith("/devices") ? productRoutePaths.settings
      : path.startsWith("/people") ? productRoutePaths.people : buildMessagesClassicRoute(null));
  }

  // Context values keep their identity while nothing they carry changes, so the shell's readers
  // (every panel and slot) do not re-render with each shell render.
  const contextMode = contextLabel === null ? "none" as const : "overlay" as const;
  const contextShown = drawer.side === "right" && !suspended;
  const setSide = drawer.setSide;
  const context = useMemo(() => ({
    mode: contextMode, shown: contextShown, suspended,
    reveal: () => setSide("right"), hide: () => setSide(null),
  }), [contextMode, contextShown, setSide, suspended]);
  const drawerLatest = useRef({ go, voiceChannel });
  drawerLatest.current = { go, voiceChannel };
  const drawerOpen = drawer.side === "left";
  const shellDrawer = useMemo<ShellDrawer>(() => ({ open: drawerOpen, setOpen: (open, focus) => {
    const { go: navigateTo, voiceChannel: voice } = drawerLatest.current;
    if (open && focus === "voice" && voice) navigateTo(buildSpaceChannelRoute(voice.spaceId, voice.channelId));
    else setSide(open ? "left" : null);
  } }), [drawerOpen, setSide]);
  const controls = [
    { id: "people", path: productRoutePaths.people, label: copy.tabs.people, Icon: Users },
    { id: "messages", path: buildMessagesClassicRoute(null), label: copy.tabs.chats, Icon: MessageCircle },
    { id: "home", path: productRoutePaths.home, label: copy.tabs.home, Icon: House },
    { id: "spaces", path: productRoutePaths.spaces, label: copy.tabs.spaces, Icon: Building2 },
    { id: "settings", path: productRoutePaths.settings, label: copy.tabs.settings, Icon: Settings },
  ].filter(item => !lite || item.id !== "spaces");

  return <ShellMetricsContext.Provider value={metrics}>
    <ShellDrawerContext.Provider value={shellDrawer}>
    <ContextColumnContext.Provider value={context}>
    <RegionHostsContext.Provider value={hosts}>
    <MobileHeaderSearchContext.Provider value={searchControl}>
    <MobileHeaderBackContext.Provider value={backControl}>
    <ScenePlacementContext.Provider value={placement}>
    <BuildingsProvider accountId={accountId} spaces={spaces}>
    <MobileTabContext.Provider value={tab}>
      <div ref={root} data-platform="mobile" data-mobile-shell=""
        data-chat={dmOpen ? "" : undefined}
        data-channel={channelOpen ? "open" : "none"}
        data-page={page ? "open" : undefined} data-list={messagesList ? "messages" : spacesList ? "spaces" : undefined}
        data-overview={homeOpen || spacesList ? "" : undefined}
        data-drawer={drawer.side ?? "closed"} data-backdrop={backdrop ? "" : undefined} data-scope="shell" data-part="root"
        className="mobile-shell hub-scope-shell hub-part-root" {...drawer.gestureProps}>
        <div className="mobile-main" inert={drawer.side !== null || undefined}>
          <header className="mobile-header" data-search={headerSearch?.open ? "open" : "closed"}>
            <MobileThemeChrome />
            <div ref={mountHost(hosts.mobileCover ?? null)} className="mobile-header-cover" />
            {/* Keyed: a tap on Back that closes a tab's search never lands on the logo that replaces it. */}
            {tabRoot && !headerSearch?.open && headerBack === null ? <MobileSyncStatusLogo key="sync" accountId={accountId} /> :
              <HubIconButton key="leading" label={page || dmOpen || headerBack || headerSearch?.open ? copy.back : copy.menu} icon={page || dmOpen || headerBack || headerSearch?.open ? <ArrowLeft size={24} /> : <Menu size={24} />}
                data-mobile-action={page || dmOpen || headerBack || headerSearch?.open ? "back" : "left"} onClick={headerSearch?.open ? headerSearch.close : headerBack ?? (dmOpen ? () => go(buildMessagesClassicRoute(null)) : page ? back : () => drawer.setSide("left"))} />}
            {tab !== null ? <div className="mobile-header-title hub-scope-shell hub-part-stage-header" data-tab-title="">
              <h1 className="mobile-title-fallback" dir="auto">{copy.tabs[tab === "messages" ? "chats" : tab]}</h1>
            </div> : <div className="mobile-header-title hub-scope-shell hub-part-stage-header">
              <div ref={mountHost(hosts.stageHeader)} className="mobile-route-header" hidden />
              <div ref={mountHost(hosts.mobilePrimary ?? null)} className="mobile-header-primary" hidden={!primaryVisible} />
              <span className="mobile-title-fallback" hidden={primaryVisible} lang={featureTitleVisible ? featureTitle?.lang : undefined} data-user-text={featureTitleVisible && featureTitle?.userText ? "" : undefined} dir="auto">{featureTitleVisible && featureTitle ? featureTitle.text : homeOpen ? messages.shell.routes.home : title}</span>
            </div>}
            {/* Page actions first, then the shell's own search and bell at the end (#m27). */}
            {!headerSearch?.open && <div ref={mountHost(hosts.mobileTools ?? null)} className="mobile-header-tools" />}
            {/* A tab root has no details drawer of its own (People: a tap on a person opens their sheet). */}
            {!dmOpen && !headerSearch?.open && !tabRoot && !page && contextLabel !== null && !suspended && (
              <HubIconButton
                label={path.startsWith(`${productRoutePaths.spaces}/`)
                  ? copy.members : contextLabel}
                icon={path.startsWith(`${productRoutePaths.spaces}/`) ? <Users size={24} /> : <MoreHorizontal size={24} />}
                data-mobile-action="right" onClick={() => drawer.setSide("right")} />
            )}
            <div ref={mountHost(hosts.mobileSearch ?? null)} className="mobile-header-search" hidden={headerSearch === null} />
            {!dmOpen && !headerSearch?.open && !inSettings && <MobileInboxBell />}
          </header>
          <div className="mobile-global-call-strip"><MobileVoiceBar /></div>
          <RoutedPushBanner />
          <div ref={mountHost(hosts.stageNotice)} className="mobile-notice" />
          {/* #34: above every page, the chat list included (the stage notice host follows the route deck). */}
          <UnusedDevicesStrip accountId={accountId} inline />
          <main className="hub-scope-shell hub-part-stage mobile-stage" data-scope="shell" data-part="stage" data-region="stage">
            {backdropKept && Backdrop !== null && <div className="mobile-backdrop" data-shown={backdrop ? "" : undefined} aria-hidden="true"><Backdrop place={stageSpace ? placeOfSpace(stageSpace) : homePlace()} /></div>}
            {/* The reading paper over the backdrop stays still while a page enters, so the picture never shows through. */}
            {backdrop && <div className="mobile-stage-paper" aria-hidden="true" />}
            <div ref={list} className="mobile-main-list" hidden={!messagesList} inert={!messagesList || undefined}
              onScroll={event => { if (messagesList) listScroll.current = event.currentTarget.scrollTop; }} />
            <div ref={stage} data-scope="shell" data-part="stage-content" className="product-view hub-scope-shell hub-part-stage-content mobile-stage-content">
              <MobileRouteDeck accountId={accountId} />
            </div>
          </main>
          {!channelOpen && !page && <MobileNavigation label={messages.shell.regions.sysnav} onNavigate={go}
            items={controls.map(({ id, path: destination, label }) => ({ id: id as MobileDestination, destination, label,
              active: id === "messages" ? path.startsWith("/messages") : id === "home" ? homeOpen : path.startsWith(destination),
              firstRun: id === "spaces" && firstRunSpaces
                ? { hint: "spaces" as const, placement: "top-start" }
                : id === "people" && firstRunFriends
                  ? { hint: "friends" as const, placement: "top-start" }
                  : undefined }))} />}
        </div>
        <div ref={drawer.scrimRef} className="mobile-drawer-scrim" aria-hidden="true" onClick={() => drawer.setSide(null)} />
        <div ref={drawer.leftRef} className="mobile-drawer mobile-drawer-left" data-side="left" inert={drawer.side !== "left" || undefined}
          role="dialog" aria-modal={drawer.side === "left" || undefined} aria-label={copy.menu}>
          <nav className="mobile-dock" aria-label={messages.shell.regions.switcher}>
            <HubIconButton label={copy.tabs.home} icon={<House size={24} />} aria-current={homeOpen ? "page" : undefined} onClick={() => go(productRoutePaths.home)} />
            <HubIconButton label={copy.tabs.chats} icon={<MessageCircle size={24} />} aria-current={messagesList ? "page" : undefined} onClick={() => go(buildMessagesClassicRoute(null))} />
            <HubIconButton label={copy.tabs.people} icon={<Users size={24} />} aria-current={peopleRoot ? "page" : undefined} onClick={() => go(productRoutePaths.people)} />
            {!lite && <span className="mobile-dock-rule" />}
            {!lite && <SwitcherHost accountId={accountId} data={switcher} firstRunHint={false} render={props => <MobileDock {...props} />} />}
            {!lite && <HubIconButton label={messages.shell.routes.spaces} icon={<Building2 size={24} />} onClick={() => go(productRoutePaths.spaces)} />}
          </nav>
          <section className="mobile-nav">
            <div className="mobile-drawer-heading"><span className="mobile-drawer-title" data-user-text={navLabel !== null && path.startsWith(`${productRoutePaths.spaces}/`) ? "" : undefined}>{navLabel ?? copy.menu}</span><HubIconButton label={copy.close} icon={<CloseIcon size={22} />} onClick={() => drawer.setSide(null)} /></div>
            <div ref={navHeader} className="hub-scope-shell hub-part-nav-header-host" />
            {/* The scroll box must keep a box of its own: the desktop host class is display:contents. */}
            <div ref={nav} className="mobile-nav-body hub-scope-shell" />
            {!navLabel && <div className="mobile-nav-fallback">{controls.map(({ id, path: destination, label, Icon }) => <button key={id} type="button" onClick={() => go(destination)}><Icon size={22} />{label}</button>)}</div>}
            <div className="mobile-nav-footer"><NavFooter accountId={accountId} profile={profile} spaces={spaces} /></div>
          </section>
        </div>
        <div ref={drawer.rightRef} className="mobile-drawer mobile-drawer-right" data-side="right" inert={drawer.side !== "right" || undefined}
          role="dialog" aria-modal={drawer.side === "right" || undefined} aria-label={contextLabel ?? copy.members}>
          <div className="mobile-drawer-heading"><span className="mobile-drawer-title">{contextLabel === null ? copy.members : withUserText(contextLabel, contextName)}</span><HubIconButton label={copy.close} icon={<CloseIcon size={22} />} onClick={() => drawer.setSide(null)} /></div>
          <div ref={mountHost(hosts.mobileActions ?? null)} className="mobile-context-tools" />
          <div ref={mountHost(hosts.context)} className="mobile-context-body hub-scope-shell hub-part-context-content" />
        </div>
      </div>
      {Shader && <Shader shell={root} routeKey={path} />}
      {/* Phone headers keep their own slots: the Downloads window opens from the sync status only. */}
      <DownloadsWindow accountId={accountId} />
      <PerfTourHost accountId={accountId} />
      <ConnectivityNotice />
    </MobileTabContext.Provider>
    </BuildingsProvider>
    </ScenePlacementContext.Provider>
    </MobileHeaderBackContext.Provider>
    </MobileHeaderSearchContext.Provider>
    </RegionHostsContext.Provider>
    </ContextColumnContext.Provider>
    </ShellDrawerContext.Provider>
  </ShellMetricsContext.Provider>;
}
