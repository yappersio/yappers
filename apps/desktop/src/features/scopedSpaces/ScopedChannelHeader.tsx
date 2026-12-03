import { Blocks, Hash, Images, Lock, Megaphone, MessagesSquare, Pin, UsersRound } from "lucide-react";
import { useRef, useState, type Ref } from "react";
import { MobileHeaderActions } from "../../mobile/MobileHeaderActions";
import { MobileChannelIdentity } from "../../mobile/MobileChannelIdentity";
import { MobileChannelTool } from "../../mobile/MobileChannelTool";
import { MobileHeaderCover } from "../../mobile/MobileHeaderCover";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { ChannelMuteToggle } from "../../app/notifications/ChannelMuteToggle";
import type { ScopedCoverSummary } from "../../bridge/scopedCoverBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { GameIcon } from "../../shared/ui/icons/game/GameIcon";
import { useGameIconStatus } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { coverObjectPosition, useCoverImage } from "./coverImages";
import { useFollowedThreadUnread } from "./threads/ScopedSidebarThreads";

import {
  ScopedChannelSearchField,
  type ScopedChannelSearchFieldHandle,
} from "./ScopedChannelSearchField";
import { ScopedChannelTopic } from "./ScopedChannelTopic";

/**
 * The channel's cover behind its header: drawn only once the browser decoded it, so a cover that
 * is still being fetched, or that cannot be loaded, leaves the header as it is without one. The
 * header's height never depends on it; the layer fills the header and fades toward the actions.
 */
function ChannelHeaderCover({ spaceId, channelId, cover }: { spaceId: string; channelId: string; cover: ScopedCoverSummary }) {
  const image = useCoverImage(spaceId, channelId, cover);
  const [loaded, setLoaded] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const source = image.status === "ready" ? image.url : null;
  const identity = JSON.stringify([channelId, cover.operationId, source]);
  const latest = useRef(identity);
  latest.current = identity;
  if (source === null || failed === identity) return null;
  const layer = (
    <span data-scope="channel-header" data-part="cover" aria-hidden="true"
      data-ready={loaded === identity ? "" : undefined}
      className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-cover"
    >
      <img key={identity} data-scope="channel-header" data-part="cover-image" src={source} alt=""
        draggable={false} decoding="async" style={{ objectPosition: coverObjectPosition(cover) }}
        onLoad={() => { if (latest.current === identity) setLoaded(identity); }}
        onError={() => { if (latest.current === identity) setFailed(identity); }}
        className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-cover-image"
      />
    </span>
  );
  // A phone has one app bar for the whole stage: the layer goes behind all of it.
  return isMobileRuntime() ? <MobileHeaderCover>{layer}</MobileHeaderCover> : layer;
}

export interface ScopedChannelHeaderProps {
  spaceId: string;
  channel: ScopedChannelSummary;
  /** The channel's category name, when it has one (Relay's kicker). */
  categoryName: string | null;
  membersOpen: boolean;
  onToggleMembers(): void;
  /** The id of the context column this header's people icon controls (`hub-shell-context`, or its overlay). */
  membersControlsId?: string | null;
  pinsOpen: boolean;
  onTogglePins(): void;
  /** The Threads list is open; threads are offered only where `onToggleThreads` is given. */
  threadsOpen?: boolean;
  onToggleThreads?(): void;
  /** The shared-content panel (test round 1, T23) is open. */
  sharedOpen: boolean;
  onToggleShared(): void;
  searchOpen: boolean;
  onSearchOpenChange(open: boolean): void;
  onSearchSubmitted(): void;
  onEnterResults(): void;
  searchRef: Ref<ScopedChannelSearchFieldHandle>;
}

/**
 * The text channel's stage header (design-system 10.2): `#` (a lock for a
 * private channel, a megaphone for one the reader only reads; the channel's
 * own icon in place of any of them) and the
 * channel name as the stage heading in the channel-title role, "Private"
 * and "Read only" labels, then the actions -- the search field (Ctrl+F)
 * and the Members toggle (no concept draws a settings gear here: channel
 * settings open from the channel's row). The bell before them mutes the
 * channel's notifications on this device (plan slice T5). The Pinned toggle
 * shows while the channel has pins (or its list is open): no concept draws
 * it, and an empty list is nothing to open. The shared-content button (test
 * round 1, T23) opens the channel's media, files and links in the context
 * column.
 *
 * Every part carries an anatomy hook, so each experience's skin draws the
 * header its concept shows: Relay's category kicker line is rendered here
 * and shown only by its skin. The channel's topic sits under its name (test round 1, T29b):
 * one line, and a click opens a long one in full (`ScopedChannelTopic`).
 */
export function ScopedChannelHeader({
  spaceId,
  channel,
  categoryName,
  membersOpen,
  onToggleMembers,
  membersControlsId = null,
  pinsOpen,
  onTogglePins,
  threadsOpen = false,
  onToggleThreads,
  sharedOpen,
  onToggleShared,
  searchOpen,
  onSearchOpenChange,
  onSearchSubmitted,
  onEnterResults,
  searchRef,
}: ScopedChannelHeaderProps) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const TypeIcon = useDecor("ChannelTypeIcon");
  const readOnly = channel.mode === "read_only";
  const app = channel.channelType === "app";
  const forum = channel.channelType === "forum";
  const threadsUnread = useFollowedThreadUnread(channel.channelId);
  const Icon = app ? Blocks : forum ? MessagesSquare : channel.isPrivate ? Lock : readOnly ? Megaphone : Hash;
  // The channel's own icon (test round 1, T19), unless the library does not have it.
  const ownIcon = useGameIconStatus(channel.icon) === "unknown" ? null : channel.icon;

  return (
    <div
      data-scope="channel-header"
      data-part="root"
      data-private={channel.isPrivate ? "" : undefined}
      data-read-only={readOnly ? "" : undefined}
      data-cover={channel.cover === undefined ? undefined : ""}
      className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-root"
    >
      {channel.cover !== undefined && <ChannelHeaderCover spaceId={spaceId} channelId={channel.channelId} cover={channel.cover} />}
      <div data-scope="channel-header" data-part="heading" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-heading">
        {categoryName !== null && (
          <p data-scope="channel-header" data-part="kicker" data-type="micro" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker">
            <span data-user-text="" aria-hidden="true">{categoryName}</span>
          </p>
        )}
        <div data-scope="channel-header" data-part="title-row" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-title-row">
          {ownIcon === null ? (
            <TypeIcon kind={app ? "app" : channel.isPrivate ? "private" : readOnly ? "announcement" : "text"}>
              <Icon aria-hidden="true" size={20} data-scope="channel-header" data-part="icon"
                className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-icon" />
            </TypeIcon>
          ) : (
            <span data-scope="channel-header" data-part="icon" data-custom="" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-icon">
              <GameIcon id={ownIcon} size={20} />
            </span>
          )}
          {/* The typeface's own "#", for the skins whose concept sets it in type (Relay). */}
          {ownIcon === null && !channel.isPrivate && !readOnly && !forum && (
            <span data-scope="channel-header" data-part="glyph" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-glyph">
              #
            </span>
          )}
          <div data-scope="channel-header" data-part="title-line" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-title-line">
            <h1 data-scope="channel-header" data-part="title" data-type="channel-title" data-truncate="" data-user-text="" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-title">
              {channel.name}
            </h1>
            {channel.isPrivate && (
              <span data-scope="channel-header" data-part="label" data-kind="private" data-type="badge" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-label">
                {text.privateLabel}
              </span>
            )}
            {readOnly && (
              <span data-scope="channel-header" data-part="label" data-kind="read-only" data-type="badge" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-label">
                {text.readOnlyLabel}
              </span>
            )}
          </div>
          {channel.topic !== null && <ScopedChannelTopic channelName={channel.name} topic={channel.topic} />}
        </div>
      </div>
      <MobileHeaderActions data-scope="channel-header" data-part="actions" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-actions">
        <ScopedChannelSearchField
          ref={searchRef}
          spaceId={spaceId}
          channelId={channel.channelId}
          channelName={channel.name}
          open={searchOpen}
          onOpenChange={onSearchOpenChange}
          onSubmitted={onSearchSubmitted}
          onEnterResults={onEnterResults}
        />
        <span data-scope="channel-header" data-part="tool" data-tool="mute" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
          <ChannelMuteToggle spaceId={spaceId} channelId={channel.channelId} />
        </span>
        {onToggleThreads !== undefined && (
          <span data-scope="channel-header" data-part="tool" data-tool="threads" data-unread={threadsUnread ? "" : undefined} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
            <MobileChannelTool
              label={messages.threads.threadsOpen}
              pressed={threadsOpen}
              icon={<MessagesSquare aria-hidden="true" />}
              onClick={onToggleThreads}
            />
            {threadsUnread && <HubVisuallyHidden>{messages.threads.threadsHeaderUnread}</HubVisuallyHidden>}
          </span>
        )}
        {!forum && (channel.pinnedCount > 0 || pinsOpen) && (
          <span data-scope="channel-header" data-part="tool" data-tool="pins" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
            <MobileChannelTool
              label={text.pinnedMessages}
              pressed={pinsOpen}
              icon={<Pin aria-hidden="true" />}
              onClick={onTogglePins}
            />
          </span>
        )}
        <span data-scope="channel-header" data-part="tool" data-tool="shared" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
          <MobileChannelTool
            label={messages.sharedContent.open}
            pressed={sharedOpen}
            shortcut={{ keys: [messages.shell.keys.ctrl, messages.shell.keys.shift, messages.shell.keys.names.f] }}
            icon={<Images aria-hidden="true" />}
            onClick={onToggleShared}
          />
        </span>
        <span data-scope="channel-header" data-part="tool" data-tool="members" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
          <MobileChannelTool
            label={text.members}
            pressed={membersOpen}
            ariaExpanded={membersOpen}
            ariaControls={membersControlsId ?? undefined}
            icon={<UsersRound aria-hidden="true" />}
            onClick={onToggleMembers}
          />
        </span>
      </MobileHeaderActions>
      {isMobileRuntime() && <MobileChannelIdentity key={channel.channelId} channel={channel} />}
    </div>
  );
}

/** The header's shape while the Space's channel list loads (design-system 10.2). */
export function ScopedChannelHeaderSkeleton() {
  return (
    <div data-scope="channel-header" data-part="root" data-skeleton="" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-root">
      <span data-scope="channel-header" data-part="skeleton" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-skeleton">
        <HubSkeleton shape="circle" />
        <HubSkeleton width="medium" />
      </span>
    </div>
  );
}
