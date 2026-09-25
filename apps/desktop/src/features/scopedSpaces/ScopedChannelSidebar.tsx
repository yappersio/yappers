import { Hash, Lock, Plus, Settings, UsersRound } from "lucide-react";
import { useState } from "react";
import { NavLink } from "react-router";

import {
  buildSpaceChannelRoute,
  productLocationState,
} from "../../app/router/routeDescriptors";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedChannelMoveControls } from "./ScopedChannelMoveControls";
import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import { ScopedVoiceChannelItem } from "./ScopedVoiceChannelItem";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import {
  groupScopedChannels,
  scopedListPhase,
  scopedUnreadDisplay,
} from "./scopedSpaceViewModel";

/** What the sidebar shows of Space voice (plan slice V9), gathered by `useScopedSidebarVoice`. */
export interface ScopedSidebarVoice {
  /** Each voice channel's participants by channel id; a channel not yet fetched has none. */
  participants: Readonly<Record<string, readonly ScopedVoiceParticipant[]>>;
  /** The voice channel of this Space this device is in, if any. */
  connectedChannelId: string | null;
  joiningChannelId: string | null;
  busy: boolean;
  /** Device keys speaking in `connectedChannelId`. */
  speaking: ReadonlySet<string>;
  participantName(participant: ScopedVoiceParticipant): string;
  onJoin(channelId: string): void;
}

const NOBODY: readonly ScopedVoiceParticipant[] = [];
const NOBODY_SPEAKING: ReadonlySet<string> = new Set();

/** Channels grouped under their categories (uncategorised first), unread badges, a lock on a private channel (ADR 0055 plan slice S36c; the backend lists only channels the account reads), a create-channel trigger and per-channel reorder controls for the Space owner, and the Members/Space settings side-panel triggers (ADR 0055 plan slices S7b2b brief item 4 and S7b2c brief items 1/3/5). `onOpenMembers`/`onOpenSettings` and `activeSidePanel` are owned by `ScopedSpacesRoute`, the same "route owns the toggle, presentational children call back" split the create-channel dialog already uses. `canOpenSettings` (ADR 0055 plan slice S36b) is the route's own call: the owner, or an account holding `manage_roles`. Plan slice V9: a voice channel sits among the text channels with a speaker icon and its participants under it, and one click joins it (`ScopedVoiceChannelItem`); `voice` carries what that needs. Plan slice V9b: `onOpenChannelSettings`, `null` unless the account may manage channels, opens a voice channel's own settings panel from its row's hover gear -- named by channel id, since it may target a channel other than the route's active one; `channelSettingsChannelId` marks which one, if any, is currently open. */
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
  channelSettingsChannelId,
  onOpenChannelSettings,
  voice,
}: {
  accountId: string;
  spaceId: string;
  isOwner: boolean;
  canOpenSettings: boolean;
  entry: ScopedQueryEntry | null;
  activeChannelId: string | null;
  activeSidePanel: "members" | "settings" | "channel" | null;
  onOpenMembers(): void;
  onOpenSettings(): void;
  /** The voice channel whose settings panel is currently open, if any. */
  channelSettingsChannelId: string | null;
  /** Opens a voice channel's settings panel by id; `null` while the account may not manage channels. */
  onOpenChannelSettings: ((channelId: string) => void) | null;
  voice: ScopedSidebarVoice;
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
                  if (channel.channelType === "voice") {
                    const connected = voice.connectedChannelId === channel.channelId;
                    return (
                      <li key={channel.channelId} className="scoped-voice-channel">
                        <ScopedVoiceChannelItem
                          channel={channel}
                          participants={voice.participants[channel.channelId] ?? NOBODY}
                          connected={connected}
                          joining={voice.joiningChannelId === channel.channelId}
                          busy={voice.busy}
                          speaking={connected ? voice.speaking : NOBODY_SPEAKING}
                          participantName={voice.participantName}
                          onJoin={() => voice.onJoin(channel.channelId)}
                          onOpenSettings={
                            onOpenChannelSettings !== null
                              ? () => onOpenChannelSettings(channel.channelId)
                              : null
                          }
                          settingsOpen={channelSettingsChannelId === channel.channelId}
                        />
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
                  }
                  const unread =
                    channel.unreadCount > 0
                      ? scopedUnreadDisplay(channel.unreadCount, localeTag)
                      : null;
                  return (
                    <li key={channel.channelId}>
                      <NavLink
                        to={buildSpaceChannelRoute(spaceId, channel.channelId)}
                        state={productLocationState(accountId)}
                        data-active={activeChannelId === channel.channelId ? "true" : "false"}
                        data-private={channel.isPrivate ? "true" : undefined}
                        aria-current={activeChannelId === channel.channelId ? "page" : undefined}
                        className="scoped-channel-link"
                      >
                        {channel.isPrivate ? (
                          <Lock aria-hidden="true" size={15} />
                        ) : (
                          <Hash aria-hidden="true" size={15} />
                        )}
                        <span className="scoped-channel-name">{channel.name}</span>
                        {channel.isPrivate && (
                          <span className="hub-visually-hidden">
                            {messages.scopedSpaces.privateChannel}
                          </span>
                        )}
                        {unread !== null && (
                          <span
                            className="scoped-channel-unread"
                            aria-label={messages.scopedSpaces.unreadCount(unread)}
                          >
                            {unread}
                          </span>
                        )}
                      </NavLink>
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
