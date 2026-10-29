import {
  AudioLines,
  HeadphoneOff,
  Headphones,
  Mic,
  MicOff,
  PhoneOff,
  TriangleAlert,
} from "lucide-react";
import type { ReactNode } from "react";

import { StageNoticeSlot, useSuspendContextColumn } from "../../../app/shell/RegionSlots";
import { useStageNotices } from "../../../app/shell/StageFrame";
import type { DmCall, DmCallMediaError } from "../../../bridge/dmCallsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { useCallMediaStage } from "../../calls/useCallMedia";
import { PeerStream } from "../../screenShare/PeerStream";
import { ShareScreenIconButton } from "../../screenShare/ScreenSharePanelSection";
import { useAnnouncedScreenSharer } from "../../screenShare/screenShareStore";
import { CameraIconButton, PeerCameraView, SelfCameraView } from "../../screenShare/CameraViews";
import { useWatchingCamera } from "../../screenShare/cameraHooks";
import { useShareScreenAvailable } from "../../screenShare/useScreenShare";
import {
  VoiceLocalMuteFlag,
  useVoiceParticipantMenu,
} from "../../scopedSpaces/ScopedVoiceParticipantMenu";
import { ScopedVoiceSettingsPopover } from "../../scopedSpaces/ScopedVoiceSettings";
import { VoiceClock } from "../../scopedSpaces/ScopedVoiceStage";
import { voiceShortcut } from "../../scopedSpaces/ScopedVoiceStageBar";
import { retryScopedVoiceMedia } from "../../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { cancelStartingDmCall, hangUpDmCall, toggleDmCallFlag } from "./dmCallActions";
import {
  dmCallDisplay,
  dmCallHeldStage,
  dmCallWith,
  type DmCallDisplay,
  type DmHeldStage,
} from "./dmCallModel";
import { usePeerName } from "./dmCallPeer";
import { dmCallStore, useDmCallStore, type DmCallCommand } from "./dmCallStore";
import { useDmCallSpeakers } from "./useDmCallSpeakers";
import { isMobileRuntime } from "../../../shared/platform/mobileRuntime";
import { MobileDmCallView } from "../../../mobile/MobileDmCallView";
import { StreamStage } from "../../screenShare/StreamStage";
import { openAppSettings, refusalNeedsSettings } from "../../../shared/platform/appSettings";

/**
 * The stage notice slot of the conversation with `peerAccountId` while a call with them is
 * calling, ringing, connecting or running: the view of the call between the header and the
 * history. It declares the notice so the slot's height is reserved before it shows.
 */
export function DmCallStageSlot({
  accountId,
  peerAccountId,
}: {
  accountId: string;
  peerAccountId: string;
}) {
  const call = useDmCallStore((state) => state.accountId === accountId ? dmCallWith(state.state, peerAccountId) : null);
  const held = call === null ? null : dmCallHeldStage(call);
  // A call this device is starting with them, before the start's answer names it (#8).
  const starting = useDmCallStore((state) => state.accountId === accountId && call === null
    && state.outgoing?.peerAccountId === peerAccountId ? state.outgoing : null);
  const shown = held !== null || starting !== null;
  useCallMediaStage(shown);
  useStageNotices(shown);
  // The call takes the conversation: the side panel steps aside while it shows (#8), and comes
  // back as it was when the call ends.
  useSuspendContextColumn(shown);
  if (starting !== null) {
    return (
      <StageNoticeSlot>
        <StartingDmCallStage accountId={accountId} peerAccountId={peerAccountId} cancelled={starting.cancelled} />
      </StageNoticeSlot>
    );
  }
  if (call === null || held === null) return null;
  return (
    <StageNoticeSlot>
      <ConnectedDmCallStage accountId={accountId} call={call} stage={held} />
    </StageNoticeSlot>
  );
}

/** "Calling…" with Cancel while the start command is on its way (#8): no call id exists yet. */
function StartingDmCallStage({ accountId, peerAccountId, cancelled }: {
  accountId: string;
  peerAccountId: string;
  cancelled: boolean;
}) {
  const { messages } = useI18n();
  const peerName = usePeerName(peerAccountId);
  const selfName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const { muted, deafened } = useDmCallStore((state) => state.state);
  const own = selfName !== null && selfName.trim().length > 0 ? selfName : messages.voice.you;
  const cancel = () => cancelStartingDmCall(dmCallStore);
  if (isMobileRuntime()) return <MobileDmCallView callId="starting" connectedAtMs={null} stage="calling" display="calling"
    self={{ accountId, name: own }} peer={{ accountId: peerAccountId, name: peerName }} mediaActive={false}
    speakers={[]} muted={muted} deafened={deafened} mediaError={null} pending={cancelled ? "hangUp" : null} starting sharer={null}
    renderStream={() => null} renderCamera={() => null} selfCamera={null} onToggleMute={() => undefined} onToggleDeafen={() => undefined}
    onHangUp={cancel} onRetryMedia={() => undefined} />;
  return (
    <DmCallStage
      stage="calling"
      display="calling"
      self={{ accountId, name: own }}
      peer={{ accountId: peerAccountId, name: peerName }}
      connectedAtMs={null}
      speakers={[]}
      muted={muted}
      deafened={deafened}
      mediaError={null}
      pending={cancelled ? "hangUp" : null}
      starting
      onToggleMute={() => undefined}
      onToggleDeafen={() => undefined}
      onHangUp={cancel}
      onRetryMedia={() => undefined}
    />
  );
}

function ConnectedDmCallStage({
  accountId,
  call,
  stage,
}: {
  accountId: string;
  call: DmCall;
  stage: DmHeldStage;
}) {
  const { messages } = useI18n();
  const peerName = usePeerName(call.peerAccountId);
  const selfName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const { muted, deafened, mediaError, mediaActive } = useDmCallStore((state) => state.state);
  const pending = useDmCallStore((state) => state.pending);
  const sharer = useAnnouncedScreenSharer(call.peerAccountId);
  const cameraShown = useWatchingCamera();
  const speakers = useDmCallSpeakers(call.callId);
  const own = selfName !== null && selfName.trim().length > 0 ? selfName : messages.voice.you;
  if (isMobileRuntime()) return <MobileDmCallView key={call.callId} callId={call.callId} connectedAtMs={call.connectedAtMs} stage={stage} display={dmCallDisplay(stage, mediaError)}
    self={{ accountId, name: own }} peer={{ accountId: call.peerAccountId, name: peerName }} mediaActive={mediaActive}
    speakers={speakers} muted={muted} deafened={deafened} mediaError={mediaError} pending={pending} sharer={sharer}
    renderStream={name => <StreamStage name={name} />} renderCamera={name => <PeerCameraView name={name} />} selfCamera={<SelfCameraView flip />}
    onToggleMute={() => void toggleDmCallFlag(dmCallStore, "mute")} onToggleDeafen={() => void toggleDmCallFlag(dmCallStore, "deafen")}
    onHangUp={() => void hangUpDmCall(dmCallStore)} onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)} />;
  return (
    <DmCallStage
      stage={stage}
      display={dmCallDisplay(stage, mediaError)}
      self={{ accountId, name: own }}
      peer={{ accountId: call.peerAccountId, name: peerName }}
      connectedAtMs={call.connectedAtMs}
      speakers={speakers}
      muted={muted}
      deafened={deafened}
      mediaError={mediaError}
      pending={pending}
      stream={
        <div className="hub-camera-call">
          {cameraShown ? <PeerCameraView name={peerName} /> : <PeerStream name={peerName} sharer={sharer} />}
          <SelfCameraView />
        </div>
      }
      onToggleMute={() => void toggleDmCallFlag(dmCallStore, "mute")}
      onToggleDeafen={() => void toggleDmCallFlag(dmCallStore, "deafen")}
      onHangUp={() => void hangUpDmCall(dmCallStore)}
      onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)}
    />
  );
}

interface Person {
  accountId: string;
  name: string;
}

/**
 * The call's view in the conversation, presentational: the two people side by side -- this
 * device's account with its mute and deafen, the friend with the look's pulsing ring while their
 * devices ring; each wears the speaking ring while they speak (`speakers`), as on the voice
 * stage. The friend opens the voice stage's menu of the person (a click, Enter, Space, a
 * right-click, the Menu key or Shift+F10): their volume here and Mute for me. Then what the call
 * is doing ("Calling...", "Ringing...", "Connecting...", or how
 * long it has run), the media error with Try again, and Mute, Deafen, Share screen (T13), the
 * voice settings and Cancel or Hang up. While a command runs the controls wait. The friend's
 * screen share (`stream`) takes the top of the view: a line with Watch, then the stream itself.
 */
export function DmCallStage({
  stage,
  display,
  self,
  peer,
  connectedAtMs,
  speakers,
  muted,
  deafened,
  mediaError,
  pending,
  starting = false,
  stream,
  onToggleMute,
  onToggleDeafen,
  onHangUp,
  onRetryMedia,
}: {
  stage: DmHeldStage;
  display: DmCallDisplay;
  self: Person;
  peer: Person;
  connectedAtMs: number | null;
  /** The accounts that speak in the call now. */
  speakers: readonly string[];
  muted: boolean;
  deafened: boolean;
  mediaError: DmCallMediaError | null;
  pending: DmCallCommand | null;
  /** The start is on its way (#8): only Cancel works until the call exists. */
  starting?: boolean;
  /** The friend's screen share and the stage to watch it on (T13). */
  stream?: ReactNode;
  onToggleMute(): void;
  onToggleDeafen(): void;
  onHangUp(): void;
  onRetryMedia(): void;
}) {
  const { messages } = useI18n();
  const text = messages.calls;
  const voice = messages.voice;
  const busy = pending !== null;
  const flagsBusy = busy || starting;
  const shareShown = useShareScreenAvailable();
  const ringingOut = stage === "calling" || stage === "ringing";
  const selfSpeaking = speakers.includes(self.accountId);
  const peerSpeaking = speakers.includes(peer.accountId);
  const peerMenu = useVoiceParticipantMenu({
    accountId: peer.accountId,
    name: peer.name,
    isLocal: false,
    spaceId: null,
    pressable: true,
  });
  const stateText =
    display === "calling"
      ? text.calling
      : display === "ringing"
        ? text.ringing
        : display === "connecting"
          ? text.connecting
          : display === "no_audio"
            ? voice.connectedNoAudio
            : text.inCall;
  return (
    <section
      data-scope="dm-call"
      data-part="root"
      data-stage={stage}
      data-display={display}
      aria-label={text.stageLabel(peer.name)}
      className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-root"
    >
      {stream !== undefined && (
        <div data-scope="dm-call" data-part="stream"
          className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-stream"
        >
          {stream}
        </div>
      )}
      <div data-scope="dm-call" data-part="people"
        className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-people"
      >
        <div data-scope="dm-call" data-part="person" data-side="self"
          data-speaking={selfSpeaking ? "" : undefined}
          className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-person"
        >
          <HubAvatar
            seed={self.accountId}
            name={self.name}
            size="3xl"
            flags={{ muted, deafened }}
            speaking={selfSpeaking}
            standalone={false}
          />
          <span
            data-scope="dm-call"
            data-part="name"
            data-truncate=""
            data-user-text=""
            className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-name"
          >
            {self.name}
          </span>
        </div>
        <span data-scope="dm-call" data-part="link" aria-hidden="true"
          className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-link"
        >
          <i />
          <i />
          <i />
        </span>
        <div data-scope="dm-call" data-part="person" data-side="peer"
          data-speaking={peerSpeaking ? "" : undefined}
          aria-label={text.peerVolumeLabel(peer.name)}
          className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-person"
          {...peerMenu.targetProps}
        >
          <HubAvatar
            seed={peer.accountId}
            name={peer.name}
            size="3xl"
            speaking={ringingOut || peerSpeaking}
            standalone={false}
          />
          <span
            data-scope="dm-call"
            data-part="name"
            data-truncate=""
            data-user-text=""
            className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-name"
          >
            {peer.name}
          </span>
          <VoiceLocalMuteFlag accountId={peer.accountId} scope="dm-call" />
          {peerMenu.layer}
        </div>
      </div>
      <div data-scope="dm-call" data-part="status"
        className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-status"
      >
        <p data-scope="dm-call" data-part="state" data-display={display} role="status"
          className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-state"
        >
          <AudioLines aria-hidden="true" size={15} />
          <span data-scope="dm-call" data-part="state-text"
            className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-state-text"
          >
            {stateText}
          </span>
          {connectedAtMs !== null && (
            <span data-scope="dm-call" data-part="clock"
              className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-clock"
            >
              <VoiceClock sinceMs={connectedAtMs} label={voice.inCallFor} />
            </span>
          )}
        </p>
        {mediaError !== null && (
          <p data-scope="dm-call" data-part="notice" role="alert"
            className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-notice"
          >
            <TriangleAlert aria-hidden="true" size={14} />
            <span data-scope="dm-call" data-part="notice-text"
              className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-notice-text"
            >
              {voice.mediaError(mediaError)}
            </span>
            <HubButton variant="link" size="xs"
              onClick={refusalNeedsSettings(mediaError) ? openAppSettings : onRetryMedia}>
              {refusalNeedsSettings(mediaError) ? voice.openSettings : voice.retryMedia}
            </HubButton>
          </p>
        )}
      </div>
      <div data-scope="dm-call" data-part="controls" role="group" aria-label={voice.callControls}
        className="hub-has-scope hub-scope-dm-call hub-has-part hub-part-controls"
      >
        <HubIconButton
          label={voice.mute}
          pressed={muted}
          disabled={flagsBusy}
          shortcut={voiceShortcut("mute", voice)}
          icon={muted ? <MicOff size={18} /> : <Mic size={18} />}
          onClick={onToggleMute}
        />
        <HubIconButton
          label={voice.deafen}
          pressed={deafened}
          disabled={flagsBusy}
          shortcut={voiceShortcut("deafen", voice)}
          icon={deafened ? <HeadphoneOff size={18} /> : <Headphones size={18} />}
          onClick={onToggleDeafen}
        />
        {shareShown && (
          <ShareScreenIconButton
            part="dm-share"
            size="md"
            canShare={stage === "in_call"}
            description={messages.screenShare.goLiveWith(peer.name)}
          />
        )}
        <CameraIconButton disabled={stage !== "in_call" || flagsBusy} />
        <ScopedVoiceSettingsPopover part="dm-settings" />
        <HubButton
          variant="danger"
          icon={<PhoneOff size={18} aria-hidden="true" />}
          aria-label={ringingOut ? text.cancelCallLabel(peer.name) : text.hangUpLabel(peer.name)}
          state={pending === "hangUp" ? "busy" : "idle"}
          disabled={busy}
          onClick={onHangUp}
        >
          {ringingOut ? text.cancelCall : text.hangUp}
        </HubButton>
      </div>
    </section>
  );
}
