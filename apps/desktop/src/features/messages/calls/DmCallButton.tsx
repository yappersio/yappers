import { Phone, PhoneCall, PhoneIncoming, PhoneOutgoing, Video } from "lucide-react";
import type { ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";

import { startDmCall } from "./dmCallActions";
import { dmCallButtonState, dmCallWith, type DmCallButtonState } from "./dmCallModel";
import { dmCallStore, useDmCallStore } from "./dmCallStore";

const ICONS: Record<DmCallButtonState, ReactNode> = {
  ready: <Phone aria-hidden="true" />,
  pending: <Phone aria-hidden="true" />,
  offline: <Phone aria-hidden="true" />,
  calling: <PhoneOutgoing aria-hidden="true" />,
  incoming: <PhoneIncoming aria-hidden="true" />,
  in_call: <PhoneCall aria-hidden="true" />,
};

/**
 * The call button of a direct conversation's header (sized and dressed as its neighbours,
 * `channel-header` / `tool`): starts a voice or video call. It reads what the device is
 * doing: with this friend it says so (calling them, them calling, in a call) and waits; a command
 * running anywhere, or a network that is not ready, disables it too, so a double click starts one
 * call. A call with someone else or a voice channel is not in the way: starting asks first
 * (`callArbiter.ts`).
 */
export function DmCallButton({ peerAccountId, name, video }: {
  peerAccountId: string; name: string; video: boolean;
}) {
  const call = useDmCallStore((state) => dmCallWith(state.state, peerAccountId));
  const pending = useDmCallStore((state) => state.pending !== null);
  const networkReady = useCanonicalStore(
    (state) =>
      state.loadState.kind === "ready" &&
      state.loadState.snapshot.backend.network.state === "ready",
  );
  return (
    <DmCallButtonView
      state={dmCallButtonState({ call, pending, networkReady, peerAccountId })}
      name={name}
      video={video}
      onStart={() => void startDmCall(dmCallStore, peerAccountId, video)}
    />
  );
}

/** The button itself, presentational: only `ready` starts a call. */
export function DmCallButtonView({
  state,
  name,
  video,
  onStart,
}: {
  video: boolean;
  state: DmCallButtonState;
  name: string;
  onStart(): void;
}) {
  const text = useI18n().messages.calls;
  const label =
    state === "offline"
      ? text.callOffline
      : state === "calling"
        ? text.callingThem(name)
        : state === "incoming"
          ? text.theyAreCalling(name)
          : state === "in_call"
            ? video ? text.startVideoCall(name) : text.inCallWith(name)
            : video ? text.startVideoCall(name) : text.startCall(name);
  return (
    <HubIconButton
      size="md"
      label={label}
      icon={video ? <Video aria-hidden="true" /> : ICONS[state]}
      disabled={state !== "ready"}
      data-call-kind={video ? "video" : "voice"}
      data-call-state={state}
      onClick={onStart}
    />
  );
}
