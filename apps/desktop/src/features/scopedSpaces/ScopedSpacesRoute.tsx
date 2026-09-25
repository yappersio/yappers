import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router";

import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedChannelSettingsPanel } from "./ScopedChannelSettingsPanel";
import { ScopedChannelSidebar } from "./ScopedChannelSidebar";
import { ScopedChannelView } from "./ScopedChannelView";
import { ScopedMemberPanel } from "./ScopedMemberPanel";
import { ScopedSpaceRail } from "./ScopedSpaceRail";
import { ScopedSpaceSettingsPanel } from "./ScopedSpaceSettingsPanel";
import { ScopedVoicePanelContainer } from "./ScopedVoicePanel";
import { canManageScopedChannels } from "./scopedChannelAccessModel";
import { resolveScopedRouteSelection } from "./scopedRouteSelection";
import { useScopedRouteQuerySync } from "./scopedRouteQuerySync";
import { checkScopedSpaceDeparture, type ScopedListedSpace } from "./scopedSpaceDeparture";
import {
  fetchScopedChannelAccess,
  fetchScopedJoinRequests,
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
} from "./scopedSpaceQueries";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { useScopedVoiceStore } from "./scopedVoiceStore";
import { useScopedSidebarVoice } from "./useScopedSidebarVoice";
import { useScopedSpacesInvalidationOwner } from "./useScopedSpacesInvalidationOwner";

type ScopedSidePanel = "members" | "settings" | "channel" | null;

const NO_PERMISSIONS: readonly ScopedPermission[] = [];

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
 *
 * ADR 0055 plan slice S36b: the open Space's summary states the local
 * account's own permissions, which gate the role controls. Space settings
 * opens to the owner and to any account holding `manage_roles`, and the
 * Space's roles are fetched beside the member list and, for such an account,
 * with the settings panel.
 *
 * ADR 0055 plan slice S36c: an account holding `manage_channels` opens the
 * open channel's own settings -- its access list, fetched with the Space's
 * members and roles to name the grantees -- from the channel view, as a third
 * side panel keyed by channel; and a channel the local account reads only
 * shows its composer disabled.
 *
 * Plan slice V9: voice channels list among the text channels with their
 * participants (`useScopedSidebarVoice`), and a click joins one without
 * leaving the open text channel; a voice channel reached by its route shows
 * a prompt, never a timeline. While this device is in a voice channel, the
 * voice panel sits at the bottom left, under the rail and the sidebar.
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
  const isOwner = activeSpace?.isOwner ?? false;
  const permissions = activeSpace?.permissions ?? NO_PERMISSIONS;
  const canManageRoles = permissions.includes("manage_roles");
  const canManageChannels = canManageScopedChannels(permissions);
  const settingsSpace = activeSpace !== null && (isOwner || canManageRoles) ? activeSpace : null;
  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  const categories = channelsEntry?.kind === "channels" ? channelsEntry.categories : [];
  const activeChannel = channels.find((channel) => channel.channelId === activeChannelId) ?? null;
  const sidebarVoice = useScopedSidebarVoice(accountId, activeSpaceId, channels, contacts);
  const voiceConnected = useScopedVoiceStore((state) => (state.voice?.channel ?? null) !== null);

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
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(activeSpaceId ?? ""));
  const accessEntry = useScopedSpaceQuery(
    accountId,
    scopedChannelAccessKey(activeSpaceId ?? "", activeChannelId ?? ""),
  );
  const channelSettingsVisible =
    sidePanel === "channel" && activeChannelId !== null && canManageChannels;

  useEffect(() => {
    if (activeSpaceId === null) return;
    if (sidePanel === "members") {
      void fetchScopedSpaceMembers(scopedSpaceQueryStore, activeSpaceId);
      void fetchScopedSpaceModeration(scopedSpaceQueryStore, activeSpaceId);
      void fetchScopedSpaceRoles(scopedSpaceQueryStore, activeSpaceId);
    } else if (sidePanel === "settings") {
      if (isOwner) void fetchScopedJoinRequests(scopedSpaceQueryStore, activeSpaceId);
      if (canManageRoles) void fetchScopedSpaceRoles(scopedSpaceQueryStore, activeSpaceId);
    }
  }, [activeSpaceId, sidePanel, isOwner, canManageRoles]);

  useEffect(() => {
    if (activeSpaceId === null || activeChannelId === null || !channelSettingsVisible) return;
    void fetchScopedChannelAccess(scopedSpaceQueryStore, activeSpaceId, activeChannelId);
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, activeSpaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, activeSpaceId);
  }, [activeSpaceId, activeChannelId, channelSettingsVisible]);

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
      data-side-panel-visible={
        activeSpaceId !== null &&
        (sidePanel === "members" ||
          (sidePanel === "settings" && settingsSpace !== null) ||
          channelSettingsVisible)
          ? "true"
          : "false"
      }
      data-voice-panel-visible={voiceConnected ? "true" : "false"}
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
          isOwner={isOwner}
          canOpenSettings={settingsSpace !== null}
          entry={channelsEntry}
          activeChannelId={activeChannelId}
          activeSidePanel={sidePanel}
          onOpenMembers={() => setSidePanel((current) => (current === "members" ? null : "members"))}
          onOpenSettings={() => setSidePanel((current) => (current === "settings" ? null : "settings"))}
          voice={sidebarVoice}
        />
      )}
      <section className="scoped-spaces-main" aria-label={messages.scopedSpaces.mainLabel}>
        {activeChannel?.channelType === "voice" ? (
          <p className="scoped-spaces-prompt">{messages.voice.voiceChannelPrompt}</p>
        ) : activeSpaceId !== null && activeChannelId !== null ? (
          <ScopedChannelView
            accountId={accountId}
            spaceId={activeSpaceId}
            channelId={activeChannelId}
            channelName={activeChannel?.name ?? ""}
            mode={activeChannel?.mode ?? "read_write"}
            entry={messagesEntry}
            channelSettingsOpen={channelSettingsVisible}
            onOpenChannelSettings={
              canManageChannels
                ? () => setSidePanel((current) => (current === "channel" ? null : "channel"))
                : null
            }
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
          isOwner={isOwner}
          permissions={permissions}
          entry={membersEntry}
          moderationEntry={moderationEntry}
          rolesEntry={rolesEntry}
          contacts={contacts}
          onSnapshot={onSnapshot}
          onClose={() => setSidePanel(null)}
        />
      )}
      {activeSpaceId !== null && sidePanel === "settings" && settingsSpace !== null && (
        <ScopedSpaceSettingsPanel
          spaceId={activeSpaceId}
          spaceName={settingsSpace.name}
          avatar={settingsSpace.avatar}
          isOwner={settingsSpace.isOwner}
          permissions={permissions}
          channels={channels}
          categories={categories}
          requestsEntry={requestsEntry}
          rolesEntry={rolesEntry}
          onClose={() => setSidePanel(null)}
        />
      )}
      {activeSpaceId !== null && activeChannelId !== null && channelSettingsVisible && (
        <ScopedChannelSettingsPanel
          key={`${activeSpaceId}:${activeChannelId}`}
          spaceId={activeSpaceId}
          channelId={activeChannelId}
          channelName={activeChannel?.name ?? ""}
          accessEntry={accessEntry}
          membersEntry={membersEntry}
          rolesEntry={rolesEntry}
          onClose={() => setSidePanel(null)}
        />
      )}
      <ScopedVoicePanelContainer accountId={accountId} spaces={spaces} />
    </div>
  );
}
