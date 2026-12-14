import { useActiveCallOwner } from "../../calls/useCallMedia";
import { CameraIconButton } from "../../calls/CameraViews";
import { CallStripPortal } from "../../calls/CallStripPortal";
import { openCanvasCallIfActive } from "../../calls/callPresentation";
import { AudioLines, HeadphoneOff, Headphones, Mic, MicOff, PhoneOff } from "lucide-react";
import type { ReactNode } from "react";
import { useNavigate } from "react-router";

import {
  buildConversationRoute,
  productLocationState,
} from "../../../app/router/routeDescriptors";
import type { DmCall, DmCallMediaError } from "../../../bridge/dmCallsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubKbd } from "../../../shared/ui/primitive/HubKbd";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { ScreenSharePanelSection } from "../../calls/ScreenSharePanelSection";
import { SoundboardVoicePanelKey } from "../../soundboard/SoundboardCallButton";
import { ScopedVoiceSettingsPopover } from "../../scopedSpaces/ScopedVoiceSettings";
import { VoiceClock } from "../../scopedSpaces/ScopedVoiceStage";
import { voiceShortcut } from "../../scopedSpaces/ScopedVoicePanel";
import { retryScopedVoiceMedia } from "../../scopedSpaces/scopedVoiceActions";
import { scopedVoiceBindingLabel } from "../../scopedSpaces/scopedVoiceKeyBinding";
import { scopedVoiceStore, useScopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { hangUpDmCall, toggleDmCallFlag } from "./dmCallActions";
import {
  dmCallDisplay,
  dmCallHeldStage,
  dmCallStateText,
  type DmCallDisplay,
  type DmHeldStage,
} from "./dmCallModel";
import { usePeerName } from "./dmCallPeer";
import { dmCallStore, useDmCallStore, type DmCallCommand } from "./dmCallStore";
import { canOpenAppSettings, openAppSettings, refusalNeedsSettings } from "../../../shared/platform/appSettings";
import type { CallPermissionStep } from "../../calls/callPermissions";

/**
 * The call panel in the nav footer (the nav drawer on phones) while a DM call rings out,
 * connects or runs and is the active call, on every route. It reads the call store, and the
 * voice store for push-to-talk. Activating the place line opens the conversation.
 */
export function DmCallPanelContainer({ accountId }: { accountId: string }) {
  const owner = useActiveCallOwner();
  if (owner?.kind !== "dm" || owner.state.accountId !== accountId) return null;
  const call = owner.call, held = dmCallHeldStage(call);
  if (held === null) return null;
  return <><CallStripPortal />
    <ConnectedDmCallPanel accountId={accountId} call={call} stage={held} />
  </>;
}

function ConnectedDmCallPanel({
  accountId,
  call,
  stage,
}: {
  accountId: string;
  call: DmCall;
  stage: DmHeldStage;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const peerName = usePeerName(call.peerAccountId);
  const { muted, deafened, mediaError, deviceState, permissionDenied } = useDmCallStore((state) => state.state);
  const allow = useDmCallStore((state) => state.allow);
  const pending = useDmCallStore((state) => state.pending);
  const pushToTalk = useScopedVoiceStore((state) => state.voice?.pushToTalk ?? false);
  const transmitHeld = useScopedVoiceStore((state) => state.voice?.transmitHeld ?? false);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const openConversation = () => {
    // On a Canvas the floating call panel is the call's place; elsewhere the conversation is.
    if (openCanvasCallIfActive()) return;
    void navigate(buildConversationRoute(call.peerAccountId), {
      state: productLocationState(accountId),
    });
  };
  return (
    <DmCallPanel
      stage={stage}
      display={dmCallDisplay(stage, mediaError)}
      peerName={peerName}
      connectedAtMs={call.connectedAtMs}
      muted={muted}
      noMicrophone={deviceState === "no_microphone"}
      deafened={deafened}
      mediaError={mediaError}
      permissionDenied={permissionDenied}
      allow={allow}
      settingsAvailable={canOpenAppSettings()}
      pending={pending}
      pushToTalk={pushToTalk}
      transmitHeld={transmitHeld}
      pushToTalkKey={scopedVoiceBindingLabel(shortcut.binding, messages.voice)}
      cameraKey={<><CameraIconButton voicePart="panel-camera"
        disabled={pending !== null || stage !== "in_call"} />
        <SoundboardVoicePanelKey /></>}
      screenShare={
        <ScreenSharePanelSection
          description={messages.screenShare.goLiveWith(peerName)}
          canShare={stage === "in_call"}
          nameOf={() => peerName}
          sharerName={() => peerName}
          onOpenStage={openConversation}
        />
      }
      onOpenConversation={openConversation}
      onToggleMute={() => void toggleDmCallFlag(dmCallStore, "mute")}
      onToggleDeafen={() => void toggleDmCallFlag(dmCallStore, "deafen")}
      onHangUp={() => void hangUpDmCall(dmCallStore)}
      onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)}
    />
  );
}

/**
 * The panel itself, presentational: the voice panel's card (`voice-panel`, so every look draws
 * it as it draws the voice channel's) with the state line ("Calling Aiko...", "Ringing Aiko...",
 * "Connecting to Aiko...", "In call with Aiko"), the place line that opens the conversation, how
 * long the call has run, push-to-talk's hint, the media error with Try again in the reserved
 * notice line, and Mute, Deafen (`aria-pressed`), Camera, Voice settings and Hang up (Cancel
 * while the call rings out). Above them sits the screen sharing (`screenShare`, T13): Share
 * screen once the call runs, the live section while this device shares, the stream being watched.
 */
export function DmCallPanel({
  stage,
  display,
  peerName,
  connectedAtMs,
  muted,
  noMicrophone = false,
  deafened,
  mediaError,
  permissionDenied = false,
  allow = null,
  settingsAvailable = true,
  pending,
  pushToTalk,
  transmitHeld,
  pushToTalkKey,
  screenShare,
  cameraKey,
  onOpenConversation,
  onToggleMute,
  onToggleDeafen,
  onHangUp,
  onRetryMedia,
}: {
  stage: DmHeldStage;
  display: DmCallDisplay;
  peerName: string;
  connectedAtMs: number | null;
  muted: boolean;
  /** The system default found no microphone: Mute stays on, and says so. */
  noMicrophone?: boolean;
  deafened: boolean;
  mediaError: DmCallMediaError | null;
  /** The webview refused the microphone after a native answer: the call stays muted. */
  permissionDenied?: boolean;
  /** The OS permission the native answer is asking for now, if any (#187). */
  allow?: CallPermissionStep | null;
  /** Whether the platform has a Settings page for the refused permission (false on Linux). */
  settingsAvailable?: boolean;
  pending: DmCallCommand | null;
  pushToTalk: boolean;
  transmitHeld: boolean;
  pushToTalkKey: string;
  /** The screen sharing section (T13), above the controls. */
  screenShare?: ReactNode;
  cameraKey?: ReactNode;
  onOpenConversation(): void;
  onToggleMute(): void;
  onToggleDeafen(): void;
  onHangUp(): void;
  onRetryMedia(): void;
}) {
  const { messages } = useI18n();
  const text = messages.calls;
  const voice = messages.voice;
  const busy = pending !== null;
  const ringingOut = stage === "calling" || stage === "ringing";
  const state = display === "connected" || display === "no_audio" ? display : "joining";
  const stateText = allow === "microphone" ? text.allowMicrophone
    : allow === "camera" ? text.allowCamera
      : dmCallStateText(text, display, peerName);
  const notice = permissionDenied ? text.microphoneDeniedInCall
    : mediaError !== null ? voice.mediaError(mediaError) : null;

  return (
    <section
      data-scope="voice-panel"
      data-part="root"
      data-state={state}
      data-allow={allow ?? undefined}
      data-permission={permissionDenied ? "denied" : undefined}
      aria-label={text.panelLabel}
      className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-root"
    >
      <div data-scope="voice-panel" data-part="top"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-top"
      >
        <span data-scope="voice-panel" data-part="signal" aria-hidden="true"
          className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-signal"
        >
          <span data-scope="voice-panel" data-part="bars"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-bars"
          >
            <i />
            <i />
            <i />
          </span>
        </span>
        <div data-scope="voice-panel" data-part="text"
          className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-text"
        >
          <p data-scope="voice-panel" data-part="state" data-state={state} role="status"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-state"
          >
            <button type="button" aria-label={text.openConversation(peerName)} onClick={onOpenConversation}
              className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-title-button">
              <AudioLines aria-hidden="true" size={15} />
              {stateText}
            </button>
          </p>
          <div
            data-scope="voice-panel"
            data-part="where"
            data-notice={notice !== null ? "" : undefined}
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-where"
          >
            <button
              type="button"
              data-scope="voice-panel"
              data-part="place"
              aria-label={text.openConversation(peerName)}
              onClick={onOpenConversation}
              className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-place"
            >
              <span data-truncate="">
                <b data-scope="voice-panel" data-part="channel"
                  className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-channel"
                >
                  {text.panelPlace}
                </b>
              </span>
            </button>
            {pushToTalk && (
              <span
                data-scope="voice-panel"
                data-part="ptt"
                data-transmitting={transmitHeld ? "" : undefined}
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt"
              >
                <span data-scope="voice-panel" data-part="ptt-label"
                  className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt-label"
                >
                  {transmitHeld ? voice.transmitting : voice.pttShort}
                </span>
                <HubKbd keys={pushToTalkKey.split(" + ")} />
              </span>
            )}
            <HubTooltip content={notice ?? ""} kind="truncation" disabled={notice === null}>
              <span data-scope="voice-panel" data-part="notice" role="alert"
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-notice"
              >
                <span data-truncate="">{notice}</span>
              </span>
            </HubTooltip>
            {mediaError !== null && (
              <HubButton
                variant="link"
                size="xs"
                data-voice-part="media-retry"
                onClick={refusalNeedsSettings(mediaError) ? () => openAppSettings("microphone") : onRetryMedia}
              >
                {refusalNeedsSettings(mediaError) ? voice.openSettings : voice.retryMedia}
              </HubButton>
            )}
            {permissionDenied && settingsAvailable && (
              <HubButton
                variant="link"
                size="xs"
                data-voice-part="permission-settings"
                onClick={() => openAppSettings("microphone")}
              >
                {voice.openSettings}
              </HubButton>
            )}
          </div>
        </div>
        {connectedAtMs !== null && (
          <span data-scope="voice-panel" data-part="timer"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-timer"
          >
            <VoiceClock sinceMs={connectedAtMs} label={voice.inCallFor} />
          </span>
        )}
      </div>
      <p data-scope="voice-panel" data-part="line"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-line"
      >
        {pushToTalk && (
          <span data-scope="voice-panel" data-part="ptt-line"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt-line"
          >
            {transmitHeld ? voice.transmitting : voice.pushToTalkHint(pushToTalkKey)}
          </span>
        )}
      </p>
      {screenShare}
      <div data-scope="voice-panel" data-part="controls"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-controls"
      >
        <HubIconButton
          data-voice-part="panel-mute"
          label={noMicrophone ? voice.noMicrophone : voice.mute}
          pressed={muted || noMicrophone}
          disabled={busy || noMicrophone}
          shortcut={voiceShortcut("mute", voice)}
          icon={muted || noMicrophone ? <MicOff size={18} /> : <Mic size={18} />}
          onClick={onToggleMute}
        />
        <HubIconButton
          data-voice-part="panel-deafen"
          label={voice.deafen}
          pressed={deafened}
          disabled={busy}
          shortcut={voiceShortcut("deafen", voice)}
          icon={deafened ? <HeadphoneOff size={18} /> : <Headphones size={18} />}
          onClick={onToggleDeafen}
        />
        {cameraKey}
        <ScopedVoiceSettingsPopover part="panel-settings" />
        <HubButton
          variant="danger"
          data-voice-part="panel-leave"
          icon={<PhoneOff size={18} aria-hidden="true" />}
          aria-label={ringingOut ? text.cancelCallLabel(peerName) : text.hangUpLabel(peerName)}
          state={pending === "hangUp" ? "busy" : "idle"}
          disabled={busy}
          onClick={onHangUp}
        >
          {text.panelEnd}
        </HubButton>
      </div>
    </section>
  );
}
