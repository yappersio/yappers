import { AudioLines, Mic, MicOff, PhoneOff } from "lucide-react";

import { useShellDrawer } from "../../../app/shell/RegionSlots";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";

import { hangUpDmCall, toggleDmCallFlag } from "./dmCallActions";
import {
  dmCallDisplay,
  dmCallHeldStage,
  dmCallStateText,
  isRingingOut,
  type DmHeldStage,
} from "./dmCallModel";
import { usePeerName } from "./dmCallPeer";
import { dmCallStore, useDmCallStore } from "./dmCallStore";

/**
 * The compact voice chip of a DM call (design-system 9.7): below 900 px, while this device is in a
 * DM call that holds its slot, the title strip's status slot shows the call as the voice chip
 * shows a voice channel -- it is that chip (`voice-chip`, so the drawer, the focus return and every
 * look treat it alike): the waveform, the friend's name (activating it opens the drawer with focus
 * on the call panel), mute and hang up.
 */
export function DmCallChip() {
  const call = useDmCallStore((state) => state.state.call);
  const stage = call === null ? null : dmCallHeldStage(call);
  if (call === null || stage === null) return null;
  return <ConnectedDmCallChip peerAccountId={call.peerAccountId} stage={stage} />;
}

function ConnectedDmCallChip({
  peerAccountId,
  stage,
}: {
  peerAccountId: string;
  stage: DmHeldStage;
}) {
  const { messages } = useI18n();
  const drawer = useShellDrawer();
  const name = usePeerName(peerAccountId);
  const muted = useDmCallStore((state) => state.state.muted);
  const pending = useDmCallStore((state) => state.pending !== null);
  const allow = useDmCallStore((state) => state.allow);
  const text = messages.shell.voiceChip;
  const mediaError = useDmCallStore((state) => state.state.mediaError);
  const label = allow === "microphone" ? messages.calls.allowMicrophone
    : allow === "camera" ? messages.calls.allowCamera
      : dmCallStateText(messages.calls, dmCallDisplay(stage, mediaError), name);
  return (
    <div
      data-scope="voice-chip"
      data-part="root"
      data-state={drawer.open ? "hidden" : undefined}
      data-allow={allow ?? undefined}
      role="group"
      aria-label={messages.calls.panelLabel}
      inert={drawer.open || undefined}
      className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-root"
    >
      <span data-scope="voice-chip" data-part="wave" aria-hidden="true"
        className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-wave"
      >
        <AudioLines size={14} />
      </span>
      <HubTooltip content={label}>
        <button
          type="button"
          data-scope="voice-chip"
          data-part="name"
          aria-label={text.open(label)}
          onClick={() => drawer.setOpen(true, "voice")}
          className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-name"
        >
          <span data-type="caption" data-truncate="" data-user-text="">
            {name}
          </span>
        </button>
      </HubTooltip>
      <HubIconButton
        size="xs"
        data-voice-chip="mute"
        label={muted ? text.unmute : text.mute}
        pressed={muted}
        disabled={pending}
        icon={
          muted ? <MicOff size={14} aria-hidden="true" /> : <Mic size={14} aria-hidden="true" />
        }
        onClick={() => void toggleDmCallFlag(dmCallStore, "mute")}
      />
      <HubIconButton
        size="xs"
        tone="danger"
        data-voice-chip="leave"
        label={
          isRingingOut(stage)
            ? messages.calls.cancelCallLabel(name)
            : messages.calls.hangUpLabel(name)
        }
        disabled={pending}
        icon={<PhoneOff size={14} aria-hidden="true" />}
        onClick={() => void hangUpDmCall(dmCallStore)}
      />
    </div>
  );
}
