import { Hash, Lock, Plus, Settings, UsersRound } from "lucide-react";
import { useState } from "react";
import { NavLink } from "react-router";

import {
  buildSpaceChannelRoute,
  productLocationState,
} from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedChannelMoveControls } from "./ScopedChannelMoveControls";
import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedListPhase,
  scopedUnreadDisplay,
} from "./scopedSpaceViewModel";

/** Channels grouped under their categories (uncategorised first), unread badges, unavailable rows for channels the account cannot open, a create-channel trigger and per-channel reorder controls for the Space owner, and the Members/Space settings side-panel triggers (ADR 0055 plan slices S7b2b brief item 4 and S7b2c brief items 1/3/5). `onOpenMembers`/`onOpenSettings` and `activeSidePanel` are owned by `ScopedSpacesRoute`, the same "route owns the toggle, presentational children call back" split the create-channel dialog already uses. `canOpenSettings` (ADR 0055 plan slice S36b) is the route's own call: the owner, or an account holding `manage_roles`. */
export function ScopedChannelSidebar({
  accountId,
  spaceId,
  isOwner,
  canOpenSettings,
  entry,
  activeChannelId,
  activeSidePanel,
  onOpenMembers,
  onOpenSettings,
}: {
  accountId: string;
  spaceId: string;
  isOwner: boolean;
  canOpenSettings: boolean;
  entry: ScopedQueryEntry | null;
  activeChannelId: string | null;
  activeSidePanel: "members" | "settings" | null;
  onOpenMembers(): void;
  onOpenSettings(): void;
}) {
  const { localeTag, messages } = useI18n();
  const [dialogOpen, setDialogOpen] = useState(false);
  const data = entry?.kind === "channels" ? entry : null;
  const channels = data?.channels ?? [];
  const categories = data?.categories ?? [];
  const phase = scopedListPhase(entry, channels.length);
  const groups = groupScopedChannels(channels, categories);

  return (
    <SolidSurface
      as="aside"
      className="scoped-channel-sidebar"
      aria-label={messages.scopedSpaces.sidebarLabel}
    >
      <header className="scoped-channel-sidebar-header">
        <HubButton
          type="button"
          variant="quiet"
          size="compact"
          onClick={onOpenMembers}
          aria-pressed={activeSidePanel === "members"}
        >
          <UsersRound aria-hidden="true" size={15} />
          {messages.scopedSpaces.members}
        </HubButton>
        {canOpenSettings && (
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            onClick={onOpenSettings}
            aria-pressed={activeSidePanel === "settings"}
          >
            <Settings aria-hidden="true" size={15} />
            {messages.scopedSpaces.spaceSettings}
          </HubButton>
        )}
        {isOwner && (
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            onClick={() => setDialogOpen(true)}
            data-focus-origin="scoped-channel-create-trigger"
          >
            <Plus aria-hidden="true" size={15} />
            {messages.scopedSpaces.createChannel}
          </HubButton>
        )}
      </header>

      {phase === "loading" && (
        <div
          className="scoped-channel-sidebar-loading"
          role="status"
          aria-label={messages.scopedSpaces.sidebarLoading}
        >
          <HubSkeleton width="medium" />
          <HubSkeleton width="long" />
          <HubSkeleton width="short" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.sidebarErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubButton
            type="button"
            onClick={() => void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId)}
          >
            {messages.scopedSpaces.retry}
          </HubButton>
        </HubEmptyState>
      )}

      {phase === "empty" && (
        <HubEmptyState description={messages.scopedSpaces.sidebarEmpty} />
      )}

      {phase === "ready" && (
        <nav aria-label={messages.scopedSpaces.sidebarLabel}>
          {entry?.status === "error" && (
            <div className="scoped-channel-sidebar-degraded" role="alert">
              {messages.scopedSpaces.errorMessage(entry.errorCode)}
            </div>
          )}
          {groups.map((group) => (
            <div
              key={group.category?.categoryId ?? "uncategorised"}
              className="scoped-channel-group"
            >
              <h3 className="scoped-channel-group-title">
                {group.category?.name ?? messages.scopedSpaces.uncategorisedChannels}
              </h3>
              <ul>
                {group.channels.map((channel) => {
                  const unread =
                    channel.unreadCount > 0
                      ? scopedUnreadDisplay(channel.unreadCount, localeTag)
                      : null;
                  return (
                    <li key={channel.channelId}>
                      {channel.hasAccess ? (
                        <NavLink
                          to={buildSpaceChannelRoute(spaceId, channel.channelId)}
                          state={productLocationState(accountId)}
                          data-active={
                            activeChannelId === channel.channelId ? "true" : "false"
                          }
                          aria-current={
                            activeChannelId === channel.channelId ? "page" : undefined
                          }
                          className="scoped-channel-link"
                        >
                          <Hash aria-hidden="true" size={15} />
                          <span className="scoped-channel-name">{channel.name}</span>
                          {unread !== null && (
                            <span
                              className="scoped-channel-unread"
                              aria-label={messages.scopedSpaces.unreadCount(unread)}
                            >
                              {unread}
                            </span>
                          )}
                        </NavLink>
                      ) : (
                        <span
                          className="scoped-channel-link scoped-channel-unavailable"
                          aria-label={`${channel.name} (${messages.scopedSpaces.channelUnavailable})`}
                        >
                          <Lock aria-hidden="true" size={15} />
                          <span className="scoped-channel-name">{channel.name}</span>
                          <span className="scoped-channel-unavailable-label">
                            {messages.scopedSpaces.channelUnavailable}
                          </span>
                        </span>
                      )}
                      {isOwner && (
                        <ScopedChannelMoveControls
                          spaceId={spaceId}
                          channel={channel}
                          categories={categories}
                          groups={groups}
                        />
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </nav>
      )}

      {isOwner && (
        <ScopedCreateChannelDialog
          accountId={accountId}
          spaceId={spaceId}
          open={dialogOpen}
          onClose={() => setDialogOpen(false)}
        />
      )}
    </SolidSurface>
  );
}
