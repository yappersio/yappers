import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router";

import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedChannelSidebar } from "./ScopedChannelSidebar";
import { ScopedChannelView } from "./ScopedChannelView";
import { ScopedMemberPanel } from "./ScopedMemberPanel";
import { ScopedSpaceRail } from "./ScopedSpaceRail";
import { ScopedSpaceSettingsPanel } from "./ScopedSpaceSettingsPanel";
import { resolveScopedRouteSelection } from "./scopedRouteSelection";
import { useScopedRouteQuerySync } from "./scopedRouteQuerySync";
import { checkScopedSpaceDeparture, type ScopedListedSpace } from "./scopedSpaceDeparture";
import {
  fetchScopedJoinRequests,
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
} from "./scopedSpaceQueries";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { useScopedSpacesInvalidationOwner } from "./useScopedSpacesInvalidationOwner";

type ScopedSidePanel = "members" | "settings" | null;

/**
 * The scoped Space shell (ADR 0055 plan slice S7b2b, cut over to the
 * `/spaces` product route in S7b2e): the Space rail, the selected Space's
 * channel sidebar, and the selected channel's messages, laid out for
 * `/spaces`, `/spaces/:spaceId` and `/spaces/:spaceId/channels/:channelId`
 * alike -- which of the three panes render is decided entirely by
 * `resolveScopedRouteSelection`, rather than through three separate route
 * components.
 *
 * This is also the one owner component the invalidation and route-query
 * wiring mount on: `useScopedSpacesInvalidationOwner` owns this feature's
 * `app-state-changed` subscription for as long as this route stays mounted,
 * and `useScopedRouteQuerySync` fetches whatever the current selection
 * needs.
 *
 * ADR 0055 plan slice S36a: once the open Space leaves the Space list -- this
 * account left it, or its kick or ban arrived (`scopedSpaceDeparture.ts`) --
 * the route returns to `/spaces` with a short notice naming it, rather than
 * leaving that Space's panes to fail one by one.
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
  const navigate = useNavigate();
  const params = useParams<{ spaceId?: string; channelId?: string }>();
  const selection = useMemo(
    () => resolveScopedRouteSelection(params),
    [params.spaceId, params.channelId],
  );

  useScopedSpacesInvalidationOwner(accountId);
  useScopedRouteQuerySync(scopedSpaceQueryStore, selection);

  useEffect(() => {
    void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId]);

  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = listEntry?.kind === "spaceList" ? listEntry.spaces : [];

  const activeSpaceId =
    selection.kind === "space" || selection.kind === "channel" ? selection.spaceId : null;
  const activeChannelId = selection.kind === "channel" ? selection.channelId : null;

  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(activeSpaceId ?? ""));
  const messagesEntry = useScopedSpaceQuery(
    accountId,
    scopedChannelMessagesKey(activeSpaceId ?? "", activeChannelId ?? ""),
  );

  const activeSpace = spaces.find((space) => space.spaceId === activeSpaceId) ?? null;
  const ownedActiveSpace = activeSpace !== null && activeSpace.isOwner ? activeSpace : null;
  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  const categories = channelsEntry?.kind === "channels" ? channelsEntry.categories : [];
  const activeChannel = channels.find((channel) => channel.channelId === activeChannelId) ?? null;

  // The Members/Space settings side panel (ADR 0055 plan slice S7b2c, brief
  // items 1 and 3-5): a route-owned toggle, retargeted or closed -- never
  // stacked -- the same "at most one inspector" exclusivity
  // `.archive/frontend/05-utility-layer.md` describes, kept local to this
  // feature rather than the global Utility Layer (see `ScopedNameDialog.tsx`'s
  // own doc for why this feature stays self-contained for now).
  const [sidePanel, setSidePanel] = useState<ScopedSidePanel>(null);
  useEffect(() => {
    setSidePanel(null);
  }, [activeSpaceId]);

  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(activeSpaceId ?? ""));
  const moderationEntry = useScopedSpaceQuery(accountId, scopedModerationKey(activeSpaceId ?? ""));
  const requestsEntry = useScopedSpaceQuery(accountId, scopedJoinRequestsKey(activeSpaceId ?? ""));

  useEffect(() => {
    if (activeSpaceId === null) return;
    if (sidePanel === "members") {
      void fetchScopedSpaceMembers(scopedSpaceQueryStore, activeSpaceId);
      void fetchScopedSpaceModeration(scopedSpaceQueryStore, activeSpaceId);
    } else if (sidePanel === "settings") {
      void fetchScopedJoinRequests(scopedSpaceQueryStore, activeSpaceId);
    }
  }, [activeSpaceId, sidePanel]);

  // The open Space as the last settled Space list showed it, and the name of
  // one that has since left the list, for the notice `/spaces` shows until
  // another Space is opened.
  const lastListedSpace = useRef<ScopedListedSpace | null>(null);
  const [departedSpaceName, setDepartedSpaceName] = useState<string | null>(null);
  useEffect(() => {
    lastListedSpace.current = null;
    setDepartedSpaceName(null);
  }, [accountId]);
  useEffect(() => {
    if (activeSpaceId !== null) setDepartedSpaceName(null);
  }, [activeSpaceId]);
  useEffect(() => {
    if (activeSpaceId === null) return;
    const check = checkScopedSpaceDeparture(listEntry, activeSpaceId, lastListedSpace.current);
    if (check.kind === "listed") {
      lastListedSpace.current = check.space;
    } else if (check.kind === "departed") {
      lastListedSpace.current = null;
      setDepartedSpaceName(check.name);
      void navigate(productRoutePaths.spaces, {
        replace: true,
        state: productLocationState(accountId),
      });
    }
  }, [accountId, activeSpaceId, listEntry, navigate]);

  if (selection.kind === "invalid") {
    return (
      <section className="scoped-spaces-invalid" aria-labelledby="scoped-spaces-invalid-title">
        <h1 id="scoped-spaces-invalid-title">{messages.scopedSpaces.invalidLinkTitle}</h1>
        <p>{messages.scopedSpaces.invalidLinkDescription}</p>
        <HubButton
          type="button"
          onClick={() =>
            void navigate(productRoutePaths.spaces, { replace: true })
          }
        >
          {messages.scopedSpaces.backToSpaces}
        </HubButton>
      </section>
    );
  }

  return (
    <div
      className="scoped-spaces-route"
      data-sidebar-visible={activeSpaceId !== null ? "true" : "false"}
      data-side-panel-visible={activeSpaceId !== null && sidePanel !== null ? "true" : "false"}
    >
      <ScopedSpaceRail
        accountId={accountId}
        entry={listEntry}
        spaces={spaces}
        activeSpaceId={activeSpaceId}
      />
      {activeSpaceId !== null && (
        <ScopedChannelSidebar
          accountId={accountId}
          spaceId={activeSpaceId}
          isOwner={activeSpace?.isOwner ?? false}
          entry={channelsEntry}
          activeChannelId={activeChannelId}
          activeSidePanel={sidePanel}
          onOpenMembers={() => setSidePanel((current) => (current === "members" ? null : "members"))}
          onOpenSettings={() => setSidePanel((current) => (current === "settings" ? null : "settings"))}
        />
      )}
      <section className="scoped-spaces-main" aria-label={messages.scopedSpaces.mainLabel}>
        {activeSpaceId !== null && activeChannelId !== null ? (
          <ScopedChannelView
            accountId={accountId}
            spaceId={activeSpaceId}
            channelId={activeChannelId}
            channelName={activeChannel?.name ?? ""}
            entry={messagesEntry}
          />
        ) : activeSpaceId === null && departedSpaceName !== null ? (
          <p className="scoped-spaces-prompt scoped-spaces-notice" role="status">
            {messages.scopedSpaces.spaceDepartedNotice(departedSpaceName)}
          </p>
        ) : (
          <p className="scoped-spaces-prompt">
            {activeSpaceId !== null
              ? messages.scopedSpaces.selectChannelPrompt
              : messages.scopedSpaces.selectSpacePrompt}
          </p>
        )}
      </section>
      {activeSpaceId !== null && sidePanel === "members" && (
        <ScopedMemberPanel
          spaceId={activeSpaceId}
          isOwner={activeSpace?.isOwner ?? false}
          entry={membersEntry}
          moderationEntry={moderationEntry}
          contacts={contacts}
          onSnapshot={onSnapshot}
          onClose={() => setSidePanel(null)}
        />
      )}
      {activeSpaceId !== null && sidePanel === "settings" && ownedActiveSpace !== null && (
        <ScopedSpaceSettingsPanel
          spaceId={activeSpaceId}
          spaceName={ownedActiveSpace.name}
          avatar={ownedActiveSpace.avatar}
          channels={channels}
          categories={categories}
          requestsEntry={requestsEntry}
          onClose={() => setSidePanel(null)}
        />
      )}
    </div>
  );
}
