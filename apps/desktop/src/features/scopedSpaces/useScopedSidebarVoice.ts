// Gathers what the channel sidebar shows of Space voice (plan slice V9) for
// the open Space: each voice channel's participants -- fetched when the
// channel list shows it, kept current by the channel's own invalidation --
// the voice channel this device is in there, who speaks in it, and a join
// that moves this device into another. A participant is named "You" on this
// device, by an accepted friend's display name, or else by its account id's
// prefix, as the member panel names members.

import { useEffect, useMemo } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";

import type { ScopedSidebarVoice } from "./ScopedChannelSidebar";
import { scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQueries } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";
import { joinScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceSpeakingKeys } from "./scopedVoiceModel";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";

const NOBODY: readonly ScopedVoiceParticipant[] = [];
const NOBODY_SPEAKING: ReadonlySet<string> = new Set();

export function useScopedSidebarVoice(
  accountId: string,
  spaceId: string | null,
  channels: readonly ScopedChannelSummary[],
  contacts: readonly ContactSnapshot[],
): ScopedSidebarVoice {
  const { messages } = useI18n();
  // One string per set of voice channels, so the effects and memos below
  // follow the set rather than each new channel list.
  const voiceChannelKey = channels
    .filter((channel) => channel.channelType === "voice")
    .map((channel) => channel.channelId)
    .join(",");
  const voiceChannelIds = useMemo(
    () => (voiceChannelKey === "" ? [] : voiceChannelKey.split(",")),
    [voiceChannelKey],
  );

  useEffect(() => {
    if (spaceId === null) return;
    for (const channelId of voiceChannelIds) {
      void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId);
    }
  }, [spaceId, voiceChannelIds]);

  const keys = useMemo(
    () => voiceChannelIds.map((channelId) => scopedVoiceParticipantsKey(spaceId ?? "", channelId)),
    [spaceId, voiceChannelIds],
  );
  const entries = useScopedSpaceQueries(accountId, keys);
  const localChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const speakers = useScopedVoiceStore((state) => state.speakers);
  const busy = useScopedVoiceStore((state) => state.pending !== null);
  const joiningChannelId = useScopedVoiceStore((state) => state.joiningChannelId);
  const connectedChannelId =
    localChannel !== null && localChannel.spaceId === spaceId ? localChannel.channelId : null;

  const participants = useMemo(() => {
    const byChannel: Record<string, readonly ScopedVoiceParticipant[]> = {};
    voiceChannelIds.forEach((channelId, index) => {
      const entry = entries[index];
      byChannel[channelId] = entry?.kind === "voiceParticipants" ? entry.participants : NOBODY;
    });
    return byChannel;
  }, [voiceChannelIds, entries]);

  const speaking = useMemo(
    () =>
      spaceId === null || connectedChannelId === null
        ? NOBODY_SPEAKING
        : scopedVoiceSpeakingKeys(speakers, spaceId, connectedChannelId),
    [speakers, spaceId, connectedChannelId],
  );

  const friendNames = useMemo(() => {
    const names = new Map<string, string>();
    for (const contact of contacts) {
      if (contact.state === "accepted" && contact.profile !== null) {
        names.set(contact.accountId, contact.profile.displayName);
      }
    }
    return names;
  }, [contacts]);

  const you = messages.voice.you;
  return useMemo(
    () => ({
      participants,
      connectedChannelId,
      joiningChannelId,
      busy,
      speaking,
      participantName: (participant: ScopedVoiceParticipant) =>
        participant.isLocal
          ? you
          : (friendNames.get(participant.accountId) ??
            scopedAccountIdPrefix(participant.accountId)),
      onJoin: (channelId: string) => {
        if (spaceId === null) return;
        void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId);
      },
    }),
    [participants, connectedChannelId, joiningChannelId, busy, speaking, friendNames, you, spaceId],
  );
}
