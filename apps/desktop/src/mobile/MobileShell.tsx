
import { useGroupsCopy } from "../features/groups/groupsCopy";
import { MobileModeToggle } from "./MobileModeToggle";
import { useChatPreferences, setChatMode } from "../features/groups/chatPreferences";
import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { Activity, ArrowLeft, Building2, ChevronRight, Home, LogIn, Menu, MessageCircle, MoreHorizontal, Plus, Settings, Users } from "lucide-react";
import { CloseIcon } from "../shared/ui/icons/HubIcons";

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import type { AppSnapshot, ProfileSnapshot } from "../bridge/backend";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { buildMessagesClassicRoute, buildSettingsRoute, buildSpaceChannelRoute, productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { ContextColumnContext, DEFAULT_OPT_INS, RegionHostsContext, ScenePlacementContext, ShellDrawerContext, ShellMetricsContext, useContextColumnSuspended, useSlotLabel, type RegionHosts } from "../app/shell/RegionSlots";
import { mountHost } from "../app/shell/NavColumn";
import { NavFooter } from "../app/shell/NavFooter";
import { useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../i18n/I18nProvider";
import { SwitcherHost, useSwitcherItems } from "../app/shell/SwitcherHost";
import { MobileDock } from "./MobileDock";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { spaceIntentLocationState, type SpaceIntent } from "../app/shell/spaceIntents";
import { useMobileCopy } from "./mobileCopy";
import { setMobileDrawerGestureEligible } from "./nativeMetrics";
import { useMobileDrawer } from "./useMobileDrawer";
import { useMobileRouteHistory } from "./useMobileLayer";
import "./mobileShell.css";
import "./MobileTitles.css";
import { MobileThemeChrome } from "./MobileThemeChrome";
import { MobileVoiceBar, MobileVoiceContext } from "./MobileVoiceBar";
import { MobileHeaderSearchContext, type MobileHeaderSearchState } from "./MobileHeaderSearch";
import { MobileNavigation } from "./MobileNavigation";
import type { MobileDestination } from "../shared/theme/mobileKit";
import { MobileRouteDeck } from "./MobileRouteDeck";
import { useSwitcherPrefetch } from "../app/shell/switcherPrefetch";
import { MobileHeaderBackContext } from "./MobileHeaderBack";
import { homePlace, placeOfSpace, spaceIdOfPath } from "../app/shell/spaceTravel";
import { useMobileKit, useMobileSlot } from "../shared/theme/mobileKit";

const EMPTY_CONTACTS: readonly import("../bridge/backend").ContactSnapshot[] = [];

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
  const lite = useChatPreferences(accountId).mode === "lite";
  const groupCopy = useGroupsCopy();
  const contacts = useCanonicalStore(s => s.loadState.kind === "ready" && s.loadState.snapshot.account.state === "ready" ? s.loadState.snapshot.account.contacts : EMPTY_CONTACTS);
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
  const navLabel = useSlotLabel("nav");
  const [featureTitle, setFeatureTitle] = useState<{ text: string; lang?: string } | null>(null);
  const [primaryVisible, setPrimaryVisible] = useState(false);
  const [spaceActionsOpen, setSpaceActionsOpen] = useState(false);
  const [spaceActionChosen, setSpaceActionChosen] = useState(false);
  const path = location.pathname;
  const dmOpen = /^\/messages\/(classic|groups)\/[^/]+$/u.test(path);
  const channelOpen = path.includes("/channels/") || dmOpen;
  const drawerRoute = /^\/spaces\/[^/]+\/channels\/[^/]+$/u.test(path) || dmOpen;
  const drawer = useMobileDrawer(drawerRoute);
  useLayoutEffect(()=>{setMobileDrawerGestureEligible(drawerRoute);return()=>setMobileDrawerGestureEligible(false);},[accountId,path,drawerRoute]);
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const stage = useRef<HTMLDivElement>(null);
  const navHeader = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const placement = useMemo(() => ({ stage, navHeader, nav }), []);
  const metrics = useMemo(() => ({ ...DEFAULT_OPT_INS, switcherOrientation: "vertical" as const, width: "narrow" as const, short: false, compactNav: true, drawer: true }), []);
  const switcher = useSwitcherItems({ accountId, spaces, listStatus });
  useSwitcherPrefetch(accountId, listStatus === "ready" ? spaces : null);
  const voiceOwner = useMemo(() => ({ accountId, spaces }), [accountId, spaces]);
  const messagesList = path === "/messages" || path === "/messages/classic";
  const homeOpen = path === productRoutePaths.home;
  const spacesList = path === productRoutePaths.spaces;
  const topLevel = homeOpen || messagesList || spacesList || path === productRoutePaths.activity;
  // The kit owns where its world belongs; feature content keeps its own reading surfaces.
  const kit = useMobileKit();
  const Backdrop = useMobileSlot("MobileBackdrop");
  const backdrop = Backdrop !== null && (kit.backdrop === "stage" || homeOpen || spacesList);
  const stageSpace = spaceIdOfPath(path);
  const settingsIndex = path === productRoutePaths.settings;
  const page = path.startsWith("/settings") || path.startsWith("/devices") || path.startsWith("/people");
  const featureTitleVisible = channelOpen || page || (path.startsWith("/messages/") && !messagesList);
  const title = path.startsWith("/messages") ? (lite ? groupCopy.chats : messages.shell.routes.messages)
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
  useEffect(() => { drawer.setSide(null); setSpaceActionsOpen(false); }, [accountId, path]);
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
    else go(productRoutePaths.home);
  }

  function chooseSpaceAction(intent: SpaceIntent) {
    setSpaceActionChosen(true);
    setSpaceActionsOpen(false);
    void navigate(productRoutePaths.spaces, { replace: true, state: spaceIntentLocationState(accountId, intent) });
  }

  const context = {
    mode: contextLabel === null ? "none" as const : "overlay" as const,
    shown: drawer.side === "right" && !suspended, suspended,
    reveal: () => drawer.setSide("right"), hide: () => drawer.setSide(null),
  };
  const controls = [
    { id: "home", path: productRoutePaths.home, label: messages.shell.routes.home, Icon: Home },
    { id: "messages", path: buildMessagesClassicRoute(null), label: lite ? groupCopy.chats : messages.shell.routes.messages, Icon: MessageCircle },
    { id: "spaces", path: productRoutePaths.spaces, label: messages.shell.routes.spaces, Icon: Building2 },
    { id: "activity", path: productRoutePaths.activity, label: messages.shell.routes.activity, Icon: Activity },
  ].filter(item => !lite || item.id !== "spaces");

  return <ShellMetricsContext.Provider value={metrics}>
    <ShellDrawerContext.Provider value={{ open: drawer.side === "left", setOpen: (open, focus) => {
      if (open && focus === "voice" && voiceChannel) go(buildSpaceChannelRoute(voiceChannel.spaceId, voiceChannel.channelId));
      else drawer.setSide(open ? "left" : null);
    } }}>
    <ContextColumnContext.Provider value={context}>
    <RegionHostsContext.Provider value={hosts}>
    <MobileHeaderSearchContext.Provider value={searchControl}>
    <MobileHeaderBackContext.Provider value={backControl}>
    <ScenePlacementContext.Provider value={placement}>
    <MobileVoiceContext.Provider value={voiceOwner}>
      <div data-platform="mobile" data-mobile-shell="" data-channel={channelOpen ? "open" : "none"}
        data-page={page ? "open" : undefined} data-list={messagesList ? "messages" : spacesList ? "spaces" : undefined}
        data-overview={homeOpen || spacesList ? "" : undefined}
        data-drawer={drawer.side ?? "closed"} data-backdrop={backdrop ? "" : undefined} data-scope="shell" data-part="root"
        className="mobile-shell hub-scope-shell hub-part-root" {...drawer.gestureProps}>
        <div className="mobile-main" inert={drawer.side !== null || undefined}>
          <header className="mobile-header" data-search={headerSearch?.open ? "open" : "closed"}>
            <MobileThemeChrome />
            {messagesList && !headerSearch?.open ? <HubIconButton label={messages.shell.routes.settings} icon={<HubAvatar seed={accountId} name={profile?.displayName ?? ""} size="lg" standalone={false}/>} data-mobile-action="settings" onClick={()=>go(productRoutePaths.settings)}/> : topLevel && !headerSearch?.open && headerBack === null ? <span className="mobile-header-leading-space" aria-hidden="true" /> :
              <HubIconButton label={page || dmOpen || headerBack || headerSearch?.open ? copy.back : copy.menu} icon={page || dmOpen || headerBack || headerSearch?.open ? <ArrowLeft size={24} /> : <Menu size={24} />}
                data-mobile-action={page || dmOpen || headerBack || headerSearch?.open ? "back" : "left"} onClick={headerSearch?.open ? headerSearch.close : headerBack ?? (dmOpen ? () => go(buildMessagesClassicRoute(null)) : page ? back : () => drawer.setSide("left"))} />}
            <div className="mobile-header-title hub-scope-shell hub-part-stage-header" hidden={messagesList && !headerSearch?.open}>
              <div ref={mountHost(hosts.stageHeader)} className="mobile-route-header" hidden />
              <div ref={mountHost(hosts.mobilePrimary ?? null)} className="mobile-header-primary" hidden={!primaryVisible} />
              <span className="mobile-title-fallback" hidden={primaryVisible} lang={featureTitleVisible ? featureTitle?.lang : undefined} dir="auto">{featureTitleVisible && featureTitle ? featureTitle.text : spacesList ? messages.shell.routes.spaces : settingsIndex ? messages.settings.routeTitle : homeOpen ? messages.shell.routes.home : title}</span>
            </div>
            <MobileModeToggle accountId={accountId} contacts={contacts} />
            <div ref={mountHost(hosts.mobileSearch ?? null)} className="mobile-header-search" hidden={headerSearch === null} />
            {!headerSearch?.open && (homeOpen ? <HubIconButton label={messages.shell.routes.settings} icon={<Settings size={22} />} data-mobile-action="settings" onClick={() => go(productRoutePaths.settings)} />
              : messagesList ? <HubIconButton label={messages.people.title} icon={<Users size={24} />} data-mobile-action="people" onClick={() => go(productRoutePaths.people)} />
              : spacesList ? <HubIconButton label={copy.spaceActions} icon={<Plus size={24} />} data-mobile-action="space-actions" onClick={() => { setSpaceActionChosen(false); setSpaceActionsOpen(true); }} />
              : !page && contextLabel !== null && !suspended ? <HubIconButton label={path.startsWith(`${productRoutePaths.spaces}/`) ? copy.members : dmOpen ? copy.more : contextLabel}
              icon={path.startsWith(`${productRoutePaths.spaces}/`) ? <Users size={24} /> : <MoreHorizontal size={24} />}
              data-mobile-action="right" onClick={() => drawer.setSide("right")} />
              : <span className="mobile-header-action-space" aria-hidden="true" />)}
          </header>
          {headerBack === null && <div className="mobile-global-call-strip"><MobileVoiceBar /></div>}
          <div ref={mountHost(hosts.stageNotice)} className="mobile-notice" />
          <main className="hub-scope-shell hub-part-stage mobile-stage" data-scope="shell" data-part="stage" data-region="stage">
            {backdrop && Backdrop !== null && <div className="mobile-backdrop" aria-hidden="true"><Backdrop place={stageSpace ? placeOfSpace(stageSpace) : homePlace()} /></div>}
            <div ref={list} className="mobile-main-list" hidden={!messagesList} inert={!messagesList || undefined}
              onScroll={event => { if (messagesList) listScroll.current = event.currentTarget.scrollTop; }} />
            <div ref={stage} data-scope="shell" data-part="stage-content" className="product-view hub-scope-shell hub-part-stage-content mobile-stage-content">
              <MobileRouteDeck accountId={accountId} />
            </div>
          </main>
          {!channelOpen && !page && <MobileNavigation label={messages.shell.regions.sysnav} onNavigate={go}
            items={controls.map(({ id, path: destination, label }) => ({ id: id as MobileDestination, destination, label,
              active: id === "home" ? homeOpen : id === "messages" ? path.startsWith("/messages") : path.startsWith(destination) }))} />}
        </div>
        <div ref={drawer.scrimRef} className="mobile-drawer-scrim" aria-hidden="true" onClick={() => drawer.setSide(null)} />
        <div ref={drawer.leftRef} className="mobile-drawer mobile-drawer-left" data-side="left" inert={drawer.side !== "left" || undefined}
          role="dialog" aria-modal={drawer.side === "left" || undefined} aria-label={copy.menu}>
          <nav className="mobile-dock" aria-label={messages.shell.regions.switcher}>
            <HubIconButton label={messages.shell.routes.home} icon={<Home size={24} />} onClick={() => go(productRoutePaths.home)} />
            <HubIconButton label={messages.shell.routes.messages} icon={<MessageCircle size={24} />} onClick={() => go(buildMessagesClassicRoute(null))} />
            <span className="mobile-dock-rule" />
            {!lite && <SwitcherHost accountId={accountId} data={switcher} render={props => <MobileDock {...props} />} />}
            {!lite && <HubIconButton label={messages.shell.routes.spaces} icon={<Users size={24} />} onClick={() => go(productRoutePaths.spaces)} />}
          </nav>
          <section className="mobile-nav">
            <div className="mobile-drawer-heading"><span>{navLabel ?? copy.menu}</span><HubIconButton label={copy.close} icon={<CloseIcon size={22} />} onClick={() => drawer.setSide(null)} /></div>
            <div ref={navHeader} className="hub-scope-shell hub-part-nav-header-host" />
            <div ref={nav} className="mobile-nav-body hub-scope-shell hub-part-nav-content-host" />
            {!navLabel && <div className="mobile-nav-fallback">{controls.map(({ id, path: destination, label, Icon }) => <button key={id} type="button" onClick={() => go(destination)}><Icon size={22} />{label}</button>)}</div>}
            <div className="mobile-nav-footer"><NavFooter accountId={accountId} profile={profile} spaces={spaces} /></div>
          </section>
        </div>
        <div ref={drawer.rightRef} className="mobile-drawer mobile-drawer-right" data-side="right" inert={drawer.side !== "right" || undefined}
          role="dialog" aria-modal={drawer.side === "right" || undefined} aria-label={contextLabel ?? copy.members}>
          <div className="mobile-drawer-heading"><span>{contextLabel ?? copy.members}</span><HubIconButton label={copy.close} icon={<CloseIcon size={22} />} onClick={() => drawer.setSide(null)} /></div>
          <div ref={mountHost(hosts.mobileActions ?? null)} className="mobile-context-tools" />
          <div ref={mountHost(hosts.context)} className="mobile-context-body hub-scope-shell hub-part-context-content" />
        </div>
      </div>
      <HubDialog open={spacesList && spaceActionsOpen} onClose={() => setSpaceActionsOpen(false)}
        title={copy.spaceActions} closeLabel={copy.close} size="sm" returnFocus={!spaceActionChosen}>
        <div className="mobile-space-choices">
          <HubButton variant="quiet" icon={<Plus size={24} />} trailing={<ChevronRight size={20} />}
            data-space-choice="create" onClick={() => chooseSpaceAction("create")}>{messages.scopedSpaces.createSpace}</HubButton>
          <HubButton variant="quiet" icon={<LogIn size={24} />} trailing={<ChevronRight size={20} />}
            data-space-choice="join" onClick={() => chooseSpaceAction("join")}>{messages.scopedSpaces.joinWithLinkTitle}</HubButton>
        </div>
      </HubDialog>
    </MobileVoiceContext.Provider>
    </ScenePlacementContext.Provider>
    </MobileHeaderBackContext.Provider>
    </MobileHeaderSearchContext.Provider>
    </RegionHostsContext.Provider>
    </ContextColumnContext.Provider>
    </ShellDrawerContext.Provider>
  </ShellMetricsContext.Provider>;
}
