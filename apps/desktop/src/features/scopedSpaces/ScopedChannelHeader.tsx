import { Hash, Images, Lock, Megaphone, Pin, ShieldCheck, UsersRound } from "lucide-react";
import type { Ref } from "react";

import { ChannelMuteToggle } from "../../app/notifications/ChannelMuteToggle";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { useAppearance } from "../../shared/theme/useAppearance";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { GameIcon } from "../../shared/ui/icons/game/GameIcon";
import { useGameIconStatus } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";

import {
  ScopedChannelSearchField,
  type ScopedChannelSearchFieldHandle,
} from "./ScopedChannelSearchField";
import { ScopedChannelTopic } from "./ScopedChannelTopic";

export interface ScopedChannelHeaderProps {
  spaceId: string;
  channel: ScopedChannelSummary;
  /** The channel's category name, when it has one (Relay's kicker). */
  categoryName: string | null;
  /** The channel's 1-based position in the Space's list (Relay's "CH 02"). */
  position: number;
  place: PlaceRef;
  membersOpen: boolean;
  onToggleMembers(): void;
  pinsOpen: boolean;
  onTogglePins(): void;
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
 * column. The channel's encryption shows as
 * its concept draws it, all true of a Space channel: Sky's "E2EE" chip (a
 * tooltip with the full sentence), Pixel's "Encrypted", Relay's kicker
 * ending "END-TO-END ENCRYPTED"; the abbreviations read out in full.
 *
 * Every part carries an anatomy hook, so each experience's skin draws the
 * header its concept shows: Relay's kicker line ("CH 02 // LOBBY", from
 * the channel's real position and category) and Aperture's place
 * thumbnail are rendered here and shown only by their skins. The channel's
 * topic sits under its name (test round 1, T29b): one line, and a click opens
 * a long one in full (`ScopedChannelTopic`).
 */
export function ScopedChannelHeader({
  spaceId,
  channel,
  categoryName,
  position,
  place,
  membersOpen,
  onToggleMembers,
  pinsOpen,
  onTogglePins,
  sharedOpen,
  onToggleShared,
  searchOpen,
  onSearchOpenChange,
  onSearchSubmitted,
  onEnterResults,
  searchRef,
}: ScopedChannelHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const { effective } = useAppearance();
  const readOnly = channel.mode === "read_only";
  const Icon = channel.isPrivate ? Lock : readOnly ? Megaphone : Hash;
  // The channel's own icon (test round 1, T19), unless the library does not have it.
  const ownIcon = useGameIconStatus(channel.icon) === "unknown" ? null : channel.icon;
  const lang = userTextLang(channel.name);
  const ordinal = new Intl.NumberFormat(localeTag, { minimumIntegerDigits: 2 }).format(position);

  return (
    <div
      data-scope="channel-header"
      data-part="root"
      data-private={channel.isPrivate ? "" : undefined}
      data-read-only={readOnly ? "" : undefined} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-root"
    >
      {effective.experience === "lens" && <ChannelPlace place={place} />}
      <div data-scope="channel-header" data-part="heading" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-heading">
        <p data-scope="channel-header" data-part="kicker" data-type="micro" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker">
          <span data-numeric="" aria-hidden="true">
            {text.channelKicker(ordinal)}
          </span>
          {categoryName !== null && (
            <>
              <span data-scope="channel-header" data-part="kicker-rule" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker-rule">
                {" // "}
              </span>
              <span lang={userTextLang(categoryName)} aria-hidden="true">
                {categoryName}
              </span>
            </>
          )}
          {/* Relay's kicker ends with the channel's encryption. */}
          <span data-scope="channel-header" data-part="kicker-rule" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker-rule">
            {" // "}
          </span>
          <Lock aria-hidden="true" size={10} data-scope="channel-header" data-part="kicker-icon" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker-icon" />
          <span data-scope="channel-header" data-part="kicker-e2ee" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-kicker-e2ee">
            {text.e2eeStatement}
          </span>
        </p>
        <div data-scope="channel-header" data-part="title-row" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-title-row">
          {ownIcon === null ? (
            <Icon aria-hidden="true" size={20} data-scope="channel-header" data-part="icon" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-icon" />
          ) : (
            <span data-scope="channel-header" data-part="icon" data-custom="" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-icon">
              <GameIcon id={ownIcon} size={20} />
            </span>
          )}
          {/* The typeface's own "#", for the skins whose concept sets it in type (Relay). */}
          {ownIcon === null && !channel.isPrivate && !readOnly && (
            <span data-scope="channel-header" data-part="glyph" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-glyph">
              #
            </span>
          )}
          <h1 data-scope="channel-header" data-part="title" data-type="channel-title" data-truncate="" lang={lang} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-title">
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
      <div data-scope="channel-header" data-part="actions" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-actions">
        {effective.experience === "sky" && (
          <HubTooltip kind="description" content={text.channelE2eeTooltip}>
            <span data-scope="channel-header" data-part="e2ee" role="img" tabIndex={0} aria-label={text.e2eeStatement} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-e2ee">
              <Lock aria-hidden="true" size={12} />
              <span aria-hidden="true">{text.e2eeAbbreviation}</span>
            </span>
          </HubTooltip>
        )}
        {effective.experience === "pixel" && (
          <HubTooltip kind="label" content={text.e2eeStatement}>
            <span data-scope="channel-header" data-part="e2ee" role="img" tabIndex={0} aria-label={text.e2eeStatement} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-e2ee">
              <ShieldCheck aria-hidden="true" size={14} />
              <span aria-hidden="true">{text.e2eeShort}</span>
            </span>
          </HubTooltip>
        )}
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
        {(channel.pinnedCount > 0 || pinsOpen) && (
          <span data-scope="channel-header" data-part="tool" data-tool="pins" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
            <HubIconButton
              label={text.pinnedMessages}
              size="md"
              pressed={pinsOpen}
              icon={<Pin aria-hidden="true" />}
              onClick={onTogglePins}
            />
          </span>
        )}
        <span data-scope="channel-header" data-part="tool" data-tool="shared" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
          <HubIconButton
            label={messages.sharedContent.open}
            size="md"
            pressed={sharedOpen}
            shortcut={{ keys: [messages.shell.keys.ctrl, messages.shell.keys.shift, messages.shell.keys.names.f] }}
            icon={<Images aria-hidden="true" />}
            onClick={onToggleShared}
          />
        </span>
        <span data-scope="channel-header" data-part="tool" data-tool="members" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
          <HubIconButton
            label={text.members}
            size="md"
            pressed={membersOpen}
            icon={<UsersRound aria-hidden="true" />}
            onClick={onToggleMembers}
          />
        </span>
      </div>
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

/** Aperture's header window onto the Space's place (design-system 10.2 theme notes). */
function ChannelPlace({ place }: { place: PlaceRef }) {
  const art = usePlaceArt({ place, kind: "thumb", size: 176 });
  return (
    <span data-scope="channel-header" data-part="place" aria-hidden="true" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-place">
      {art.status === "url" && <img src={art.url} alt="" draggable={false} />}
    </span>
  );
}
