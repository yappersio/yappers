import { anatomyProps } from "../../shared/ui/anatomy";
import { AudioLines, HeadphoneOff, Lock, MicOff, TriangleAlert, Volume2 } from "lucide-react";
import { memo, useMemo, useState, type KeyboardEvent, type MouseEvent } from "react";

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { ParticipantLiveBadge } from "../screenShare/ParticipantLiveBadge";

import { ScopedVoiceBlockedTag } from "./ScopedBlockedNotice";
import { isTouchContextMenu } from "./ScopedChannelMoveControls";
import { useNameLook } from "./ScopedRoleName";
import { ScopedUnreadCount } from "./ScopedUnreadCount";
import { scopedVoiceDeviceKey, scopedVoiceLinkNotice } from "./scopedVoiceModel";
import { VoiceLocalMuteFlag, useVoiceParticipantMenu } from "./ScopedVoiceParticipantMenu";
import { VoiceClock, useEarliestSeen } from "./ScopedVoiceStage";
import { voiceChannelLiveSince, voiceFirstName, voiceJoinOrder } from "./voiceStageModel";

type MenuState = { position: ContextMenuPosition; anchor: HTMLElement | null } | null;

const NOBODY_LIVE: ReadonlySet<string> = new Set();

/**
 * One voice channel in the channel list (design-system 10.3): a button that
 * joins it -- moving from another voice channel -- and, with `onOpenStage`,
 * opens its voice stage in the same click (D9); on the connected channel it
 * only opens the stage. While another voice command runs the row stays
 * focusable (`aria-disabled`), so focus stays on it through a join. Under it
 * the devices taking part, in join order. `connected` marks the channel this
 * device is in, `joining` the one a join is moving to, `active` the one the
 * route shows (`aria-current`). The row spans its list's width and shows the
 * participant count, on hover or focus a "Join" hint, and on the connected
 * channel how long it has been live as far as this device knows.
 *
 * The row's actions menu (right-click, the Menu key or Shift+F10), as the
 * text channels' rows have it: `menuEntries`, the list's own entries for an
 * account that may manage channels (edit, settings, moves, delete), none for
 * anyone else. `unreadCount` draws the unread circle in the row's end when
 * it is above zero (test round 1, T40). Each participant under it has a menu
 * of its own (volume, Mute for me and the person actions in `spaceId`).
 * `live` holds the device keys that share their screen there (T13): their rows wear the LIVE
 * badge, and one click on it (`onWatch`) joins the channel and watches.
 */
export function ScopedVoiceChannelItem({
  channel,
  participants,
  connected,
  joining,
  busy,
  speaking,
  participantName,
  onJoin,
  onOpenStage,
  spaceId,
  live = NOBODY_LIVE,
  onWatch,
  active = false,
  unreadCount = 0,
  menuEntries = [],
}: {
  channel: ScopedChannelSummary;
  participants: readonly ScopedVoiceParticipant[];
  connected: boolean;
  joining: boolean;
  /** A voice command is running; joining waits for it. */
  busy: boolean;
  /** Device keys (`scopedVoiceDeviceKey`) speaking in this channel now. */
  speaking: ReadonlySet<string>;
  participantName(participant: ScopedVoiceParticipant): string;
  onJoin(): void;
  /** Opens this channel's voice stage (its route); the row then also opens it (D9). */
  onOpenStage?(): void;
  /** The Space of the channel: the participants' menus offer their person actions in it. */
  spaceId?: string;
  /** Device keys (`scopedVoiceDeviceKey`) that share their screen in this channel now. */
  live?: ReadonlySet<string>;
  /** Watches the stream of a participant that is live: joins this channel first. */
  onWatch?(participant: ScopedVoiceParticipant): void;
  /** Whether the route shows this channel now. */
  active?: boolean;
  /** The channel's unread messages the reader has not seen; a voice channel carries none today. */
  unreadCount?: number;
  /** The row's actions menu; none while the account may not manage channels. */
  menuEntries?: readonly HubMenuEntry[];
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const [menu, setMenu] = useState<MenuState>(null);
  const ordered = useMemo(() => voiceJoinOrder(participants), [participants]);
  const label = connected
    ? text.connectedChannel(channel.name)
    : joining
      ? text.joiningChannel(channel.name)
      : text.joinChannel(channel.name);
  const liveSinceMs = useEarliestSeen(
    channel.channelId,
    connected ? voiceChannelLiveSince(participants) : null,
  );
  const blocked = busy && !connected;
  const entries = menuEntries;

  function activate(event: MouseEvent<HTMLButtonElement>) {
    if (blocked) {
      event.preventDefault();
      return;
    }
    if (!connected) onJoin();
    onOpenStage?.();
  }

  return (
    <>
      <button
        type="button"
        data-scope="voice-channel"
        data-part="row"
        data-connected={connected ? "true" : "false"}
        data-active={active ? "" : undefined}
        data-private={channel.isPrivate ? "true" : undefined}
        aria-label={label}
        aria-current={active ? "page" : undefined}
        aria-busy={joining || undefined}
        aria-disabled={blocked || undefined}
        aria-haspopup={entries.length > 0 ? "menu" : undefined}
        onClick={activate}
        onContextMenu={(event: MouseEvent<HTMLButtonElement>) => {
          if (entries.length === 0) return;
          event.preventDefault();
          // A long press on a touch screen drags the row, or opens this menu once the finger
          // lifts (`startRowDrag`); the browser's own long-press menu event comes too early.
          if (isTouchContextMenu(event)) return;
          setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
        }}
        onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
          if (entries.length === 0) return;
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
        }} className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-row"
      >
        <span data-scope="voice-channel" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-icon">
          <GameIconWithFallback id={channel.icon} size={16} fallback={<Volume2 size={16} />} />
        </span>
        <span
          data-scope="voice-channel"
          data-part="name"
          data-truncate=""
          lang={userTextLang(channel.name)} className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-name"
        >
          {channel.name}
        </span>
        {channel.isPrivate && (
          <span data-scope="voice-channel" data-part="lock" aria-hidden="true" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-lock">
            <Lock size={13} />
          </span>
        )}
        <span data-scope="voice-channel" data-part="end" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-end">
          {liveSinceMs !== null && (
            <span data-scope="voice-channel" data-part="live" aria-hidden="true" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-live">
              <VoiceClock sinceMs={liveSinceMs} label={text.liveFor} />
            </span>
          )}
          {ordered.length > 0 && (
            <span data-scope="voice-channel" data-part="count" data-numeric="" aria-hidden="true" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-count">
              <span>{ordered.length}</span>
              <span data-scope="voice-channel" data-part="count-in" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-count-in">
                {text.countIn}
              </span>
            </span>
          )}
          {!connected && (
            <span data-scope="voice-channel" data-part="join-hint" aria-hidden="true" className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-join-hint">
              {text.joinHint}
            </span>
          )}
          {unreadCount > 0 && (
            <ScopedUnreadCount count={unreadCount} describe={messages.scopedSpaces.unreadCount} />
          )}
        </span>
      </button>
      {ordered.length > 0 && (
        <ul
          data-scope="voice-channel"
          data-part="participants"
          aria-label={text.participantsLabel(channel.name)} className="hub-has-scope hub-scope-voice-channel hub-has-part hub-part-participants"
        >
          {ordered.map((participant, index) => {
            const key = scopedVoiceDeviceKey(participant.accountId, participant.deviceId);
            return (
              <ScopedVoiceParticipantRow
                key={key}
                participant={participant}
                name={participantName(participant)}
                speaking={speaking.has(key)}
                last={index === ordered.length - 1}
                spaceId={spaceId}
                live={live.has(key)}
                onWatch={onWatch === undefined ? undefined : () => onWatch(participant)}
              />
            );
          })}
        </ul>
      )}
      {menu !== null && entries.length > 0 && (
        <HubContextMenuLayer
          label={text.channelActions(channel.name)}
          items={entries}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

/**
 * One participant device under its voice channel: its avatar with the pack's
 * speaking ring -- said in words for assistive technology too -- its name
 * (this account shows its own profile name on any of its devices; in full,
 * and the first word some dialects print), "(you)" on this device, its mute
 * and deafen flags, and how this device's voice link to it stands. Only a
 * relayed link warns, with a tooltip saying why; a link still connecting or
 * reconnecting shows a quiet dot. Someone the reader blocked carries the
 * Blocked notice by the name. `last` marks the list's last row (Night
 * Transit's branch ends there). Anyone but this device opens a menu of the
 * person (right-click, the Menu key or Shift+F10): their volume here, Mute
 * for me, and the person actions of `spaceId`; a person muted for me wears a
 * flag. A device that shares its screen wears the LIVE badge (T13): a click on it watches.
 */
export const ScopedVoiceParticipantRow = memo(function ScopedVoiceParticipantRow({
  participant,
  name,
  speaking,
  last = false,
  spaceId,
  live = false,
  onWatch,
}: {
  participant: ScopedVoiceParticipant;
  name: string;
  speaking: boolean;
  last?: boolean;
  spaceId?: string;
  live?: boolean;
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const notice = scopedVoiceLinkNotice(participant.link);
  const ownName = useCanonicalStore((state) => {
    const account =
      state.loadState.kind === "ready" ? state.loadState.snapshot.account : null;
    return account?.state === "ready" && account.accountId === participant.accountId
      ? (account.profile?.displayName ?? null)
      : null;
  });
  const shown = ownName !== null && ownName.trim() !== "" ? ownName : name;
  const look = useNameLook(participant.accountId);
  const menu = useVoiceParticipantMenu({
    accountId: participant.accountId,
    name: shown,
    isLocal: participant.isLocal,
    spaceId: spaceId ?? null,
  });

  return (
    <li
      {...anatomyProps("li", {
"data-scope": "voice-participant",
"data-part": "root",
"data-speaking": speaking ? "true" : "false",
"data-local": participant.isLocal ? "" : undefined,
"data-last": last ? "" : undefined,
...(menu.targetProps)
})}
    >
      <span data-scope="voice-participant" data-part="branch" aria-hidden="true" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-branch" />
      <HubAvatar
        seed={participant.accountId}
        name={shown}
        size="sm"
        speaking={speaking}
        standalone={false}
      />
      <span data-scope="voice-participant" data-part="name" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-name">
        <span
          data-scope="voice-participant"
          data-part="name-full"
          data-truncate=""
          lang={userTextLang(shown)}
          style={look.style} className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-name-full"
        >
          {shown}
        </span>
        <span
          data-scope="voice-participant"
          data-part="name-first"
          data-truncate=""
          lang={userTextLang(shown)}
          style={look.style}
          aria-hidden="true" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-name-first"
        >
          {voiceFirstName(shown)}
        </span>
        {look.badge}
        {participant.isLocal && shown !== text.you && (
          <small data-scope="voice-participant" data-part="you" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-you">
            {text.youSuffix}
          </small>
        )}
        {participant.isLocal && (
          <span data-scope="voice-participant" data-part="you-tag" aria-hidden="true" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-you-tag">
            {text.youTag}
          </span>
        )}
        {participant.blocked && <ScopedVoiceBlockedTag />}
      </span>
      {speaking && <HubVisuallyHidden>{text.speaking}</HubVisuallyHidden>}
      <span data-scope="voice-participant" data-part="flags" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-flags">
        {live && (
          <ParticipantLiveBadge
            accountId={participant.accountId}
            deviceId={participant.deviceId}
            name={shown}
            own={participant.isLocal}
            blocked={participant.blocked}
            size="sm"
            onWatch={onWatch}
          />
        )}
        {speaking && (
          <span data-scope="voice-participant" data-part="speaking-icon" aria-hidden="true" className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-speaking-icon">
            <AudioLines size={14} />
          </span>
        )}
        {participant.muted && (
          <span
            data-scope="voice-participant"
            data-part="flag"
            data-flag="muted"
            role="img"
            aria-label={text.muted} className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-flag"
          >
            <MicOff aria-hidden="true" size={14} />
          </span>
        )}
        <VoiceLocalMuteFlag accountId={participant.accountId} scope="voice-participant" />
        {participant.deafened && (
          <span
            data-scope="voice-participant"
            data-part="flag"
            data-flag="deafened"
            role="img"
            aria-label={text.deafened} className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-flag"
          >
            <HeadphoneOff aria-hidden="true" size={14} />
          </span>
        )}
        {notice === "relayed" && (
          <HubTooltip kind="description" content={text.linkRelayed(shown)}>
            <span
              data-scope="voice-participant"
              data-part="flag"
              data-flag="relayed"
              role="img"
              tabIndex={0}
              aria-label={text.linkRelayed(shown)} className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-flag"
            >
              <TriangleAlert aria-hidden="true" size={14} />
            </span>
          </HubTooltip>
        )}
        {(notice === "connecting" || notice === "reconnecting") && (
          <span data-scope="voice-participant" data-part="pending" data-link={notice} className="hub-has-scope hub-scope-voice-participant hub-has-part hub-part-pending">
            <HubVisuallyHidden>
              {notice === "connecting" ? text.linkConnecting : text.linkReconnecting}
            </HubVisuallyHidden>
          </span>
        )}
      </span>
      {menu.layer}
    </li>
  );
});
