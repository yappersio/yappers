import { Phone, PhoneCall, PhoneIncoming, PhoneOff, PhoneOutgoing, Video } from "lucide-react";
import type { ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { CameraIconButton } from "../../calls/CameraViews";

import { hangUpDmCall, startDmCall } from "./dmCallActions";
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

/** Header call controls share the busy rules; starting goes through the call arbiter. */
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
  const state = dmCallButtonState({ call, pending, networkReady, peerAccountId });
  const text = useI18n().messages.calls;
  // In this chat's call the header holds its controls, not a second way to start it.
  if (state === "in_call") {
    if (video) return <CameraIconButton mayStream />;
    return (
      <HubIconButton
        size="md"
        tone="danger"
        label={text.hangUpLabel(name)}
        data-call-kind="voice"
        data-call-state="in_call"
        icon={<PhoneOff aria-hidden="true" />}
        onClick={() => void hangUpDmCall(dmCallStore)}
      />
    );
  }
  return (
    <DmCallButtonView
      state={state}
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
