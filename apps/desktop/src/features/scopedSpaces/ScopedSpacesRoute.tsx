import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router";
import { useStore } from "zustand";

import { NavSlot, StageNoticeSlot } from "../../app/shell/RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { spaceArrivalKey } from "../../app/shell/spaceTravel";
import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { spaceCodes } from "../../shared/ui/art/spaceCode";
import { portalStore } from "../../shared/ui/portal/portalStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedSpacesEmpty, type ScopedSpacesEdge } from "./ScopedSpacesEmpty";
import { ScopedSpacesDashboard } from "./ScopedSpacesDashboard";
import { joinScopedDashboardSpaces } from "./scopedSpacesDashboardModel";
import { fetchScopedSpacesDashboard, leaseScopedSpacesDashboard } from "./scopedSpacesDashboardQuery";
import { SpaceScene } from "./SpaceScene";
import { landingChannel, rememberedChannel } from "./spaceLanding";
import { SceneActivity } from "./SceneActivity";
import { SpacesDialogsHost, useSpacesDialogs } from "./SpacesDialogsHost";
import { resolveScopedRouteSelection } from "./scopedRouteSelection";
import { useScopedRouteQuerySync } from "./scopedRouteQuerySync";
import { wasScopedSpaceDeleted } from "./scopedDeletedSpaces";
import {
  checkScopedSpaceDeparture,
  type ScopedDepartureReason,
  type ScopedListedSpace,
} from "./scopedSpaceDeparture";
import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import {
  fetchScopedSpaceChannels, fetchScopedSpaceList, fetchScopedSpaceMembers, fetchScopedSpaceRoles,
} from "./scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY, SCOPED_SPACES_DASHBOARD_KEY, scopedChannelMessagesKey, scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * At most this many scenes stay pre-rendered beside the one on screen (design-system 8.6); none
 * on a phone, whose memory and single core pay for every hidden scene's renders.
 */
function hiddenScenes(): number {
  return isMobileRuntime() ? 0 : 2;
}

/** The Space a running portal travels to, while it covers and holds (its scene pre-renders). */
function useTravelTarget(): string | null {
  return useStore(portalStore, (state) =>
    (state.phase === "cover" || state.phase === "hold") &&
    state.arrivalKey !== null &&
    state.arrivalKey.startsWith(spaceArrivalKey(""))
      ? state.arrivalKey.slice(spaceArrivalKey("").length)
      : null,
  );
}

/**
 * The Spaces route (design-system 9.3, 10.2, 10.8; plan 7.9): the open
 * Space as a `SpaceScene` in the shell's regions, and `/spaces` itself as
 * its dashboard and edge screens (loading, error, No Spaces, an invalid
 * link, the departure notice). The switcher (P2A) is the Space navigation;
 * its create and join items, deep links and direct-message cards reach the
 * create and join dialogs through `SpacesDialogsHost`.
 *
 * Besides the scene on screen, at most two scenes (none on a phone) stay pre-rendered in
 * hidden `<Activity>`: the Space just left (instant back navigation, with
 * its scroll, draft, panel and search kept) and a portal's destination
 * while it covers and holds, so the destination is laid out when the
 * portal reveals it. A hidden scene's effects pause; its region hosts wait
 * in connected, inert frames under their own shell regions.
 *
 * It is also the one owner the feature's route-query wiring mounts on
 * (`useScopedRouteQuerySync`), and it returns to `/spaces` with a notice
 * once the open Space leaves the list (this account left, its kick or ban
 * arrived, or its owner deleted it; `scopedSpaceDeparture.ts` says which,
 * and the notice says so). The cached lists' refetch on
 * their invalidations is the shell's (`useScopedSpacesInvalidationOwner` in
 * `DesktopShell`), not the route's: it runs on every route.
 */
export function ScopedSpacesRoute({
  accountId,
  contacts,
  onSnapshot,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  const params = useParams<{ spaceId?: string; channelId?: string }>();
  const selection = useMemo(() => resolveScopedRouteSelection(params), [params.spaceId, params.channelId]);
  const dialogs = useSpacesDialogs(accountId);
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );

  useScopedRouteQuerySync(scopedSpaceQueryStore, selection);

  useEffect(() => {
    void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId]);

  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const dashboardEntry = useScopedSpaceQuery(accountId, SCOPED_SPACES_DASHBOARD_KEY);
  const spaces = useMemo(() => (listEntry?.kind === "spaceList" ? listEntry.spaces : []), [listEntry]);
  const syncing = useMemo(() => (listEntry?.kind === "spaceList" ? listEntry.syncing : []), [listEntry]);
  const dashboardSpaces = useMemo(() => joinScopedDashboardSpaces(spaces,
    dashboardEntry?.kind === "spacesDashboard" ? dashboardEntry.spaces : []), [dashboardEntry, spaces]);
  const codes = useMemo(() => spaceCodes(spaces.map((space) => ({ id: space.spaceId, name: space.name }))), [spaces]);
  const activeSpaceId = selection.kind === "space" || selection.kind === "channel" ? selection.spaceId : null;
  const activeChannelId = selection.kind === "channel" ? selection.channelId : null;
  const activeSyncing = activeSpaceId === null
    ? null
    : (syncing.find((entry) => entry.spaceId === activeSpaceId) ?? null);

  // -- departure ---------------------------------------------------------------------
  const lastListedSpace = useRef<ScopedListedSpace | null>(null);
  const [departed, setDeparted] = useState<{ name: string; reason: ScopedDepartureReason } | null>(null);
  useEffect(() => {
    lastListedSpace.current = null;
    setDeparted(null);
  }, [accountId]);
  useEffect(() => {
    if (activeSpaceId !== null) setDeparted(null);
  }, [activeSpaceId]);
  useEffect(() => {
    if (activeSpaceId === null) return;
    const check = checkScopedSpaceDeparture(
      listEntry,
      activeSpaceId,
      lastListedSpace.current,
      wasScopedSpaceDeleted,
    );
    if (check.kind === "listed") {
      lastListedSpace.current = check.space;
    } else if (check.kind === "departed") {
      lastListedSpace.current = null;
      setDeparted({ name: check.name, reason: check.reason });
      void navigate(productRoutePaths.spaces, { replace: true, state: productLocationState(accountId) });
    }
  }, [accountId, activeSpaceId, listEntry, navigate]);

  // -- pre-rendered scenes -------------------------------------------------------------
  // The Space just left, derived during render: the commit that changes the
  // selection keeps its scene mounted (hidden) instead of dropping it.
  const [visit, setVisit] = useState<{ active: string | null; previous: string | null }>({
    active: activeSpaceId,
    previous: null,
  });
  let predecessor = visit.previous;
  if (visit.active !== activeSpaceId) {
    predecessor = visit.active ?? visit.previous;
    setVisit({ active: activeSpaceId, previous: predecessor });
  }
  const target = useTravelTarget();
  // A hidden Activity cannot start effects. Fetch the names and role labels
  // while the portal covers, alongside the landing page, so the first visible
  // commit needn't replace every message's provisional author. Arrival keeps
  // the same key; direct navigation still starts the reads here.
  const roster = target && spaces.some(space => space.spaceId === target) ? target : activeSpaceId;
  useEffect(() => {
    if (!roster) return;
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, roster);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, roster);
  }, [accountId, roster]);
  // A hidden scene's effects pause, so the route fetches what the portal's
  // destination will show while the portal covers: its channel list, then
  // the channel it lands on.
  useEffect(() => {
    if (target === null) return undefined;
    let current = true;
    const prefetchLanding = () => {
      const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(target)];
      if (!current || entry?.kind !== "channels") return;
      const channelId = landingChannel(target, entry.channels);
      if (channelId === null) return;
      if (scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(target, channelId)] !== undefined) return;
      void loadScopedChannelMessages(scopedSpaceQueryStore, target, channelId);
    };
    if (scopedSpaceQueryStore.getState().entries[scopedChannelsKey(target)] === undefined) {
      void fetchScopedSpaceChannels(scopedSpaceQueryStore, target).then(prefetchLanding);
    } else {
      prefetchLanding();
    }
    return () => {
      current = false;
    };
  }, [target]);
  const listed = (spaceId: string | null): spaceId is string =>
    spaceId !== null && spaces.some((space) => space.spaceId === spaceId);
  const hidden = [target, predecessor]
    .filter(listed)
    .filter((spaceId, index, all) => spaceId !== activeSpaceId && all.indexOf(spaceId) === index)
    .slice(0, hiddenScenes());
  const scenes = activeSpaceId === null ? hidden : [activeSpaceId, ...hidden];
  const sceneFor = (spaceId: string) => {
    const active = spaceId === activeSpaceId;
    return (
      <SceneActivity key={`${accountId}:${spaceId}`} identity={`${accountId}:${spaceId}`} active={active}>
        <SpaceScene
          accountId={accountId}
          spaceId={spaceId}
          space={spaces.find((space) => space.spaceId === spaceId) ?? null}
          syncingEntry={spaceId === activeSpaceId ? activeSyncing : null}
          code={codes.get(spaceId) ?? ""}
          channelId={active ? activeChannelId : rememberedChannel(spaceId)}
          active={active}
          contacts={contacts}
          localName={localName}
          onSnapshot={onSnapshot}
        />
      </SceneActivity>
    );
  };

  // -- /spaces itself ----------------------------------------------------------------------
  let edge: ScopedSpacesEdge | null = null;
  let showDashboard = false;
  if (selection.kind === "invalid") {
    edge = { kind: "invalid" };
  } else if (activeSpaceId === null) {
    // 0.0.1 test #75: Spaces still being fetched are Spaces too: the dashboard lists them.
    const fetching = listEntry?.kind === "spaceList" ? listEntry.syncing.length : 0;
    const phase = scopedListPhase(listEntry, spaces.length + fetching);
    if (departed !== null) {
      edge = { kind: "departed", name: departed.name, reason: departed.reason, onDismiss: () => setDeparted(null) };
    } else if (phase === "loading") {
      edge = { kind: "spaces-loading" };
    } else if (phase === "error") {
      edge = { kind: "spaces-error", errorCode: listEntry?.errorCode ?? null };
    } else if (phase === "empty") {
      edge = { kind: "no-spaces", onCreate: () => dialogs.show("create"), onJoin: () => dialogs.show("join") };
    } else {
      showDashboard = true;
    }
  }
  // The dashboard reads its summary only while shown; scoped events refresh it meanwhile.
  useEffect(() => {
    if (!showDashboard) return undefined;
    return leaseScopedSpacesDashboard(scopedSpaceQueryStore);
  }, [accountId, showDashboard]);

  return (
    <div data-scope="spaces-route" data-part="root" data-edge={showDashboard ? "dashboard" : edge?.kind}
      className="hub-has-scope hub-scope-spaces-route hub-has-part hub-part-root"
    >
      {showDashboard && <ScopedSpacesDashboard accountId={accountId} spaces={dashboardSpaces}
        contacts={contacts} localName={localName}
        directoryOverflow={listEntry?.kind === "spaceList" ? (listEntry.directoryOverflow ?? 0) : 0}
        loading={dashboardEntry === null || dashboardEntry.status === "loading" || dashboardEntry.status === "refreshing"}
        errorCode={dashboardEntry?.errorCode ?? listEntry?.errorCode ?? null}
        onRetry={() => { void fetchScopedSpaceList(scopedSpaceQueryStore); void fetchScopedSpacesDashboard(scopedSpaceQueryStore); }}
        onCreate={() => dialogs.show("create")} onJoin={() => dialogs.show("join")} />}
      {edge !== null && (
        <>
          <NavSlot label={text.railTitle}>
            {edge.kind === "no-spaces" && (
              <p data-scope="spaces-route" data-part="nav-note" data-type="body"
                className="hub-has-scope hub-scope-spaces-route hub-has-part hub-part-nav-note"
              >
                {text.noSpacesNavNote}
              </p>
            )}
          </NavSlot>
          {isMobileRuntime() && edge.kind === "departed"
            ? <StageNoticeSlot><ScopedSpacesEmpty edge={edge} accountId={accountId} /></StageNoticeSlot>
            : <ScopedSpacesEmpty edge={edge} accountId={accountId} />}
        </>
      )}
      {selection.kind !== "invalid" && scenes.map(sceneFor)}
      <SpacesDialogsHost accountId={accountId} dialogs={dialogs} />
    </div>
  );
}
