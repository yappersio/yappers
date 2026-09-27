import { AudioLines, HeadphoneOff, Lock, MicOff, TriangleAlert, Volume2 } from "lucide-react";
import { memo, useMemo, useState, type KeyboardEvent, type MouseEvent } from "react";

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedVoiceBlockedTag } from "./ScopedBlockedNotice";
import { scopedVoiceDeviceKey, scopedVoiceLinkNotice } from "./scopedVoiceModel";
import { VoiceClock, useEarliestSeen } from "./ScopedVoiceStage";
import { voiceChannelLiveSince, voiceFirstName, voiceJoinOrder } from "./voiceStageModel";

type MenuState = { position: ContextMenuPosition; anchor: HTMLElement | null } | null;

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
 * text channels' rows have it: "Channel settings" when `onOpenSettings` is
 * given (an account that may manage channels), then `menuEntries` (the
 * list's own entries, such as moving the channel).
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
  active = false,
  onOpenSettings,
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
  /** Whether the route shows this channel now. */
  active?: boolean;
  /** Opens this channel's settings panel; `null` while the account may not manage channels. */
  onOpenSettings: (() => void) | null;
  /** More entries for the row's actions menu, after "Channel settings". */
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
  const entries: HubMenuEntry[] = [
    ...(onOpenSettings === null
      ? []
      : [{ id: "settings", label: text.channelSettings, onSelect: onOpenSettings }]),
    ...menuEntries,
  ];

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
          setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
        }}
        onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
          if (entries.length === 0) return;
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
        }}
      >
        <span data-scope="voice-channel" data-part="icon" aria-hidden="true">
          <Volume2 size={16} />
        </span>
        <span
          data-scope="voice-channel"
          data-part="name"
          data-truncate=""
          lang={userTextLang(channel.name)}
        >
          {channel.name}
        </span>
        {channel.isPrivate && (
          <span data-scope="voice-channel" data-part="lock" aria-hidden="true">
            <Lock size={13} />
          </span>
        )}
        <span data-scope="voice-channel" data-part="end">
          {liveSinceMs !== null && (
            <span data-scope="voice-channel" data-part="live" aria-hidden="true">
              <VoiceClock sinceMs={liveSinceMs} label={text.liveFor} />
            </span>
          )}
          {ordered.length > 0 && (
            <span data-scope="voice-channel" data-part="count" data-numeric="" aria-hidden="true">
              <span>{ordered.length}</span>
              <span data-scope="voice-channel" data-part="count-in">
                {text.countIn}
              </span>
            </span>
          )}
          {!connected && (
            <span data-scope="voice-channel" data-part="join-hint" aria-hidden="true">
              {text.joinHint}
            </span>
          )}
        </span>
      </button>
      {ordered.length > 0 && (
        <ul
          data-scope="voice-channel"
          data-part="participants"
          aria-label={text.participantsLabel(channel.name)}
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
              />
            );
          })}
        </ul>
      )}
      {menu !== null && (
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
 * Transit's branch ends there).
 */
export const ScopedVoiceParticipantRow = memo(function ScopedVoiceParticipantRow({
  participant,
  name,
  speaking,
  last = false,
}: {
  participant: ScopedVoiceParticipant;
  name: string;
  speaking: boolean;
  last?: boolean;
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

  return (
    <li
      data-scope="voice-participant"
      data-part="root"
      data-speaking={speaking ? "true" : "false"}
      data-local={participant.isLocal ? "" : undefined}
      data-last={last ? "" : undefined}
    >
      <span data-scope="voice-participant" data-part="branch" aria-hidden="true" />
      <HubAvatar
        seed={participant.accountId}
        name={shown}
        size="sm"
        speaking={speaking}
        standalone={false}
      />
      <span data-scope="voice-participant" data-part="name">
        <span
          data-scope="voice-participant"
          data-part="name-full"
          data-truncate=""
          lang={userTextLang(shown)}
        >
          {shown}
        </span>
        <span
          data-scope="voice-participant"
          data-part="name-first"
          data-truncate=""
          lang={userTextLang(shown)}
          aria-hidden="true"
        >
          {voiceFirstName(shown)}
        </span>
        {participant.isLocal && shown !== text.you && (
          <small data-scope="voice-participant" data-part="you">
            {text.youSuffix}
          </small>
        )}
        {participant.isLocal && (
          <span data-scope="voice-participant" data-part="you-tag" aria-hidden="true">
            {text.youTag}
          </span>
        )}
        {participant.blocked && <ScopedVoiceBlockedTag />}
      </span>
      {speaking && <HubVisuallyHidden>{text.speaking}</HubVisuallyHidden>}
      <span data-scope="voice-participant" data-part="flags">
        {speaking && (
          <span data-scope="voice-participant" data-part="speaking-icon" aria-hidden="true">
            <AudioLines size={14} />
          </span>
        )}
        {participant.muted && (
          <span
            data-scope="voice-participant"
            data-part="flag"
            data-flag="muted"
            role="img"
            aria-label={text.muted}
          >
            <MicOff aria-hidden="true" size={14} />
          </span>
        )}
        {participant.deafened && (
          <span
            data-scope="voice-participant"
            data-part="flag"
            data-flag="deafened"
            role="img"
            aria-label={text.deafened}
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
              aria-label={text.linkRelayed(shown)}
            >
              <TriangleAlert aria-hidden="true" size={14} />
            </span>
          </HubTooltip>
        )}
        {(notice === "connecting" || notice === "reconnecting") && (
          <span data-scope="voice-participant" data-part="pending" data-link={notice}>
            <HubVisuallyHidden>
              {notice === "connecting" ? text.linkConnecting : text.linkReconnecting}
            </HubVisuallyHidden>
          </span>
        )}
      </span>
    </li>
  );
});
