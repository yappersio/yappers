import { Phone, PhoneOff, Video } from "lucide-react";
import { useEffect } from "react";
import { useNavigate } from "react-router";
import "../../../mobile/MobileCalls.css";

import { buildConversationRoute, productLocationState } from "../../../app/router/routeDescriptors";
import type { DmCall } from "../../../bridge/dmCallsBridge";
import type { CallPermissionStep } from "../../calls/callPermissions";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { announceMessage } from "../../../shared/ui/primitive/liveAnnouncer";
import { useSharing } from "../../screenShare/useScreenShare";
import { scopedChannelsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import { useScopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { acceptDmCall, declineDmCall } from "./dmCallActions";
import { dmCallRing } from "./dmCallModel";
import { usePeerName } from "./dmCallPeer";
import { dmCallStore, useDmCallStore, type DmCallCommand } from "./dmCallStore";

/**
 * The incoming call card, on every route (mounted by the shell): shows while a ring rings here.
 * It reads the ring from the call store, and the voice channel this device is in, whose name the
 * card gives as what accepting leaves -- and that accepting stops the screen share going there.
 */
export function DmCallIncomingHost({ accountId }: { accountId: string }) {
  const ring = useDmCallStore((state) => dmCallRing(state.state));
  if (ring === null) return null;
  return <ConnectedIncomingCard accountId={accountId} ring={ring} />;
}

function ConnectedIncomingCard({ accountId, ring }: { accountId: string; ring: DmCall }) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const name = usePeerName(ring.peerAccountId);
  const pending = useDmCallStore((state) => state.pending);
  const allow = useDmCallStore((state) => state.allow);
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const sharing = useSharing();
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(voiceChannel?.spaceId ?? ""));
  const channelName =
    voiceChannel !== null && channels?.kind === "channels"
      ? (channels.channels.find((channel) => channel.channelId === voiceChannel.channelId)?.name ??
        null)
      : null;

  // A ring is news even to a screen reader: said once, when it starts.
  const incoming = ring.video
    ? messages.calls.notificationVideoTitle(name)
    : messages.calls.notificationTitle(name);
  useEffect(() => {
    announceMessage(incoming, { politeness: "assertive", dedupeKey: `dm-call:${ring.callId}` });
  }, [incoming, ring.callId]);

  return (
    <DmCallIncomingCard
      peerAccountId={ring.peerAccountId}
      name={name}
      video={ring.video}
      leaves={voiceChannel === null ? null : { channelName, stopsStream: sharing }}
      pending={pending}
      allow={pending === "accept" ? allow : null}
      onAccept={() => {
        void navigate(buildConversationRoute(ring.peerAccountId), {
          state: productLocationState(accountId),
        });
        void acceptDmCall(dmCallStore, ring.callId, ring.video);
      }}
      onDecline={() => void declineDmCall(dmCallStore, ring.callId)}
    />
  );
}

/**
 * The card itself, presentational: the caller's avatar with the look's pulsing ring, their name
 * and "Incoming voice call", what accepting leaves when the device is in a voice channel (and that
 * it stops the stream shared there), and Decline and Accept. While a command runs both wait, and
 * Accept shows it is the one running.
 */
export function DmCallIncomingCard({
  peerAccountId,
  name,
  video,
  leaves,
  pending,
  allow = null,
  onAccept,
  onDecline,
}: {
  peerAccountId: string;
  name: string;
  video: boolean;
  /**
   * The voice channel accepting leaves: `null` in none, else its name if this device knows it, and
   * whether a screen share in it stops with it.
   */
  leaves: { channelName: string | null; stopsStream: boolean } | null;
  pending: DmCallCommand | null;
  /** The permission the accepted call is asking for now, if any (#187). */
  allow?: CallPermissionStep | null;
  onAccept(): void;
  onDecline(): void;
}) {
  const { messages } = useI18n();
  const text = messages.calls;
  const busy = pending !== null;
  return (
    <section data-scope="dm-call-card" data-part="root"
      data-allow={allow ?? undefined}
      aria-label={video ? text.incomingVideoCall : text.incomingLabel}
      className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-root"
    >
      <span data-scope="dm-call-card" data-part="avatar"
        className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-avatar"
      >
        <HubAvatar seed={peerAccountId} name={name} size="3xl" speaking standalone={false} />
      </span>
      <div data-scope="dm-call-card" data-part="copy"
        className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-copy"
      >
        <p
          data-scope="dm-call-card"
          data-part="name"
          data-type="author"
          data-truncate=""
          data-user-text=""
          className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-name"
        >
          {name}
        </p>
        <p data-scope="dm-call-card" data-part="caption" data-type="caption"
          role={allow !== null ? "status" : undefined}
          className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-caption"
        >
          {allow === "microphone" ? text.allowMicrophone
            : allow === "camera" ? text.allowCamera
              : video ? text.incomingVideoCall : text.incomingCaption}
        </p>
        {leaves !== null && (
          <p data-scope="dm-call-card" data-part="leaves" data-type="caption"
            className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-leaves"
          >
            {leaves.channelName === null
              ? leaves.stopsStream
                ? text.acceptLeavesUnknownStopsStream
                : text.acceptLeavesUnknown
              : leaves.stopsStream
                ? text.acceptLeavesStopsStream(leaves.channelName)
                : text.acceptLeaves(leaves.channelName)}
          </p>
        )}
      </div>
      <div data-scope="dm-call-card" data-part="actions"
        className="hub-has-scope hub-scope-dm-call-card hub-has-part hub-part-actions"
      >
        <HubButton
          variant="danger"
          icon={<PhoneOff aria-hidden="true" />}
          aria-label={text.declineCall(name)}
          state={pending === "decline" ? "busy" : "idle"}
          disabled={busy}
          onClick={onDecline}
        >
          {text.decline}
        </HubButton>
        <HubButton
          variant="primary"
          icon={video ? <Video aria-hidden="true" /> : <Phone aria-hidden="true" />}
          aria-label={text.acceptCall(name)}
          state={pending === "accept" ? "busy" : "idle"}
          disabled={busy}
          onClick={onAccept}
        >
          {text.accept}
        </HubButton>
      </div>
    </section>
  );
}
