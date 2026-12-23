import { useOffline } from "../../app/shell/connectivityModel";
import { voiceStatusKind } from "../scopedSpaces/voiceStatusModel";
import { AudioLines, PhoneOff } from "lucide-react";
import { useEffect } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedVoiceChannel } from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useGroupCallPlace } from "../groups/useGroupCallPlace";
import { fetchScopedSpaceChannels } from "../scopedSpaces/scopedSpaceQueries";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedVoiceParticipantsKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../scopedSpaces/scopedVoiceParticipantsQuery";
import { leaveScopedVoiceChannel } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

/** Participants shown before "+N". */
const MAX_FACES = 5;

/**
 * Home's voice card (decision 2026-09-28): while this device takes part in a voice
 * channel, the top of "Needs attention" says where -- the channel and the
 * Space, the participants with their speaking rings -- with "Go to room",
 * which opens the channel, and Leave, the voice panel's own leave action. It
 * reads the voice store and the queries the voice panel reads (fetching the
 * room's participants once when nothing cached them), and goes with the call.
 */
export function HomeVoiceCard({ accountId }: { accountId: string }) {
  const channel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  if (channel === null) return null;
  return <ConnectedVoiceCard accountId={accountId} channel={channel} />;
}

function ConnectedVoiceCard({ accountId, channel }: { accountId: string; channel: ScopedVoiceChannel }) {
  const { messages } = useI18n();
  const text = messages.home;
  const navigate = useNavigate();
  const leaving = useScopedVoiceStore((state) => state.pending === "leave");
  const offline = useOffline();
  const callNotice = useScopedVoiceStore((state) => state.voice?.call.notice ?? null);
  const lost = voiceStatusKind({ joining: false, offline, notice: callNotice, mediaError: null }) === "reconnecting";
  const speakers = useScopedVoiceStore((state) => state.speakers);
  const spaceList = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(channel.spaceId));
  const participantsEntry = useScopedSpaceQuery(
    accountId,
    scopedVoiceParticipantsKey(channel.spaceId, channel.channelId),
  );
  const channelsMissing = channels === null;
  useEffect(() => {
    if (channelsMissing) void fetchScopedSpaceChannels(scopedSpaceQueryStore, channel.spaceId);
  }, [channel.spaceId, channelsMissing]);
  // Home can be the first screen that shows this call's room: its participants are fetched once
  // here when nothing has cached them; the channel's own invalidation keeps them current after.
  const participantsMissing = participantsEntry === null;
  useEffect(() => {
    if (participantsMissing) {
      void fetchScopedVoiceParticipants(scopedSpaceQueryStore, channel.spaceId, channel.channelId);
    }
  }, [channel.channelId, channel.spaceId, participantsMissing]);

  const spaceName =
    spaceList?.kind === "spaceList"
      ? (spaceList.spaces.find((space) => space.spaceId === channel.spaceId)?.name ?? null)
      : null;
  const channelName =
    channels?.kind === "channels"
      ? (channels.channels.find((item) => item.channelId === channel.channelId)?.name ?? null)
      : null;
  const participants = participantsEntry?.kind === "voiceParticipants" ? participantsEntry.participants : [];
  const speaking = new Set(
    speakers.spaceId === channel.spaceId && speakers.channelId === channel.channelId
      ? speakers.speakers.map((speaker) => speaker.accountId)
      : [],
  );
  const group = useGroupCallPlace(accountId, channel.spaceId);
  const place = group !== null ? group.label :
    channelName !== null && spaceName !== null
      ? messages.voice.channelInSpace(channelName, spaceName)
      : (channelName ?? spaceName ?? messages.voice.connected);
  const shown = participants.slice(0, MAX_FACES);
  const more = participants.length - shown.length;

  return (
    <section data-scope="home-voice" data-part="root" aria-labelledby="home-voice-state"
      className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-root"
    >
      <span data-scope="home-voice" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-icon"
      >
        <AudioLines size={16} />
      </span>
      <div data-scope="home-voice" data-part="copy"
        className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-copy"
      >
        <p id="home-voice-state" data-scope="home-voice" data-part="state" data-type="caption"
          className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-state"
        >
          {lost ? messages.voice.connectionLostReconnecting : messages.voice.connected}
        </p>
        <p data-scope="home-voice" data-part="place" data-type="author" data-user-text=""
          className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-place"
        >
          {place}
        </p>
      </div>
      {shown.length > 0 && (
        <ul data-scope="home-voice" data-part="people" aria-label={text.voicePeople}
          className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-people"
        >
          {shown.map((participant) => {
            const name = participant.displayName ?? shortId(participant.accountId);
            return (
              <li key={`${participant.accountId}:${participant.deviceId}`} data-scope="home-voice" data-part="person"
                className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-person"
              >
                <HubAvatar
                  seed={participant.accountId}
                  name={name}
                  size="md"
                  speaking={speaking.has(participant.accountId)}
                />
              </li>
            );
          })}
          {more > 0 && (
            <li data-scope="home-voice" data-part="more" data-type="caption"
              className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-more"
            >
              {text.voicePeopleMore(more)}
            </li>
          )}
        </ul>
      )}
      <div data-scope="home-voice" data-part="actions"
        className="hub-has-scope hub-scope-home-voice hub-has-part hub-part-actions"
      >
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          onClick={() =>
            void navigate(group?.target ?? buildSpaceChannelRoute(channel.spaceId, channel.channelId), {
              state: productLocationState(accountId),
            })
          }
        >
          {text.voiceGoToRoom}
        </HubButton>
        <HubButton
          type="button"
          variant="danger"
          size="sm"
          state={Boolean(leaving) ? "busy" : "idle"}
          icon={<PhoneOff aria-hidden="true" size={14} />}
          onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)}
        >
          {messages.voice.leaveShort}
        </HubButton>
      </div>
    </section>
  );
}
