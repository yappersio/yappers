import { Hash, Lock, Plus } from "lucide-react";
import { useState } from "react";
import { NavLink } from "react-router";

import {
  buildScopedSpaceChannelRoute,
  productLocationState,
} from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedListPhase,
  scopedUnreadDisplay,
} from "./scopedSpaceViewModel";

/** Channels grouped under their categories (uncategorised first), unread badges, unavailable rows for channels the account cannot open, and a create-channel trigger for the Space owner (ADR 0055 plan slice S7b2b, brief item 4). */
export function ScopedChannelSidebar({
  accountId,
  spaceId,
  isOwner,
  entry,
  activeChannelId,
}: {
  accountId: string;
  spaceId: string;
  isOwner: boolean;
  entry: ScopedQueryEntry | null;
  activeChannelId: string | null;
}) {
  const { localeTag, messages } = useI18n();
  const [dialogOpen, setDialogOpen] = useState(false);
  const data = entry?.kind === "channels" ? entry : null;
  const channels = data?.channels ?? [];
  const categories = data?.categories ?? [];
  const phase = scopedListPhase(entry, channels.length);

  return (
    <SolidSurface
      as="aside"
      className="scoped-channel-sidebar"
      aria-label={messages.scopedSpaces.sidebarLabel}
    >
      {isOwner && (
        <header className="scoped-channel-sidebar-header">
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
        </header>
      )}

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
          {groupScopedChannels(channels, categories).map((group) => (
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
                          to={buildScopedSpaceChannelRoute(spaceId, channel.channelId)}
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
