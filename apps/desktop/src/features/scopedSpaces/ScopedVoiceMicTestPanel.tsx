import { TriangleAlert } from "lucide-react";
import { useAppLockPhase } from "../lock/appLockStore";
import { useEffect, type ReactNode } from "react";

import {
  MAX_VOICE_INPUT_SENSITIVITY,
  type ScopedVoiceMicTest as MicTestStatus,
} from "../../bridge/scopedVoiceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubMeter } from "../../shared/ui/primitive/HubMeter";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { scopedVoiceMicTestController } from "./scopedVoiceMicTest";
import { useScopedVoiceMicTestStore } from "./scopedVoiceMicTestStore";
import {
  scopedVoiceSensitivitySender,
  useScopedVoiceSensitivityStore,
  useShownInputSensitivity,
} from "./scopedVoiceSensitivity";
import { useScopedVoiceStore } from "./scopedVoiceStore";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { openAppSettings, refusalNeedsSettings } from "../../shared/platform/appSettings";

type VoiceText = MessageCatalog["voice"];

/** What the line under the meter says, if anything: how the test stands, in words. */
export function micTestStatusLine(
  status: MicTestStatus,
  pending: boolean,
  muted: boolean,
  text: VoiceText,
): string | null {
  if (status.error !== null) return null;
  if (status.source === "call") return muted ? text.micTestMuted : text.micTestInCall;
  if (status.active) return text.micTestListening;
  return pending ? text.micTestStarting : null;
}

/**
 * The input level with the voice gate's threshold across it: the loudest
 * sound since the last report, about twenty times a second, drawn quiet
 * while the gate holds it back. This is the only part of the voice settings
 * that follows the level, so nothing else renders with it.
 */
export function ScopedVoiceMicLevel({ sensitivity }: { sensitivity: number }) {
  const { messages } = useI18n();
  const reading = useScopedVoiceMicTestStore((state) => state.level);
  return (
    <HubMeter
      className="hub-voice-meter"
      label={messages.voice.micLevel}
      value={reading.level}
      threshold={sensitivity === 0 ? undefined : sensitivity / MAX_VOICE_INPUT_SENSITIVITY}
      passing={reading.open}
    />
  );
}

/**
 * The microphone test's controls, presentational so they render without the
 * stores: the level meter (`meter`), what it shows in words, the sensitivity
 * slider that moves the meter's threshold line, and Hear myself, which plays
 * the processed microphone back. In a call the level is the call's own and
 * hearing is off; devices that do not open say why with Try again.
 */
export function ScopedVoiceMicTestControls({
  meter,
  status,
  pending,
  errorCode,
  sensitivity,
  sensitivityErrorCode,
  sensitivityReady,
  muted,
  onSensitivityChange,
  onSensitivityCommit,
  onHearingChange,
  onRetry,
}: {
  /** The live meter (`ScopedVoiceMicLevel`). */
  meter: ReactNode;
  status: MicTestStatus;
  /** A test command is running; hearing waits for it. */
  pending: boolean;
  /** The last test command's typed refusal. */
  errorCode: string | null;
  sensitivity: number;
  sensitivityErrorCode: string | null;
  /** The voice settings are read; the sensitivity cannot be set before. */
  sensitivityReady: boolean;
  /** This device is muted in the call the meter shows. */
  muted: boolean;
  onSensitivityChange(percent: number): void;
  onSensitivityCommit(percent: number): void;
  onHearingChange(hearing: boolean): void;
  onRetry(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const line = micTestStatusLine(status, pending, muted, text);
  const inCall = status.source === "call";
  const unsupported = isMobileRuntime() && status.error === "unsupported";
  // Hearing needs the test's own devices: not in a call, not while they fail (Try again).
  const hearingUnavailable = inCall || !status.active || status.error !== null;

  return (
    <div data-scope="voice-settings" data-part="root" data-section="mic-test"
      className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-root"
    >
      <div data-scope="voice-mic-test" data-part="level"
        className="hub-has-scope hub-scope-voice-mic-test hub-has-part hub-part-level"
      >
        <span data-scope="voice-mic-test" data-part="level-label" data-type="row-title"
          className="hub-has-scope hub-scope-voice-mic-test hub-has-part hub-part-level-label"
        >
          {text.micLevel}
        </span>
        {meter}
        {line !== null && (
          <p data-scope="voice-mic-test" data-part="status" role="status" data-type="caption"
            className="hub-has-scope hub-scope-voice-mic-test hub-has-part hub-part-status"
          >
            {line}
          </p>
        )}
      </div>
      {status.error !== null && (
        <HubCallout
          data-voice-part="mic-test-error"
          tone="danger"
          icon={<TriangleAlert size={16} />}
          title={text.micTestFailed}
          actions={
            <HubButton size="sm" state={Boolean(pending) ? "busy" : "idle"} disabled={unsupported}
              onClick={refusalNeedsSettings(status.error) ? () => openAppSettings("microphone") : onRetry}>
              {refusalNeedsSettings(status.error) ? text.openSettings : text.retryMedia}
            </HubButton>
          }
        >
          {text.mediaError(status.error)}
        </HubCallout>
      )}
      <div data-scope="voice-mic-test" data-part="sensitivity"
        className="hub-has-scope hub-scope-voice-mic-test hub-has-part hub-part-sensitivity"
      >
        <HubSlider
          label={text.inputSensitivity}
          value={sensitivity}
          min={0}
          max={MAX_VOICE_INPUT_SENSITIVITY}
          step={1}
          format={text.sensitivityValue}
          disabled={!sensitivityReady || unsupported}
          onValueChange={onSensitivityChange}
          onValueCommit={onSensitivityCommit}
        />
        <p data-scope="voice-mic-test" data-part="hint" data-type="caption"
          className="hub-has-scope hub-scope-voice-mic-test hub-has-part hub-part-hint"
        >
          {text.inputSensitivityHint}
        </p>
        {sensitivityErrorCode !== null && (
          <p data-scope="voice-settings" data-part="error" role="alert"
            className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-error"
          >
            {messages.scopedSpaces.errorMessage(sensitivityErrorCode)}
          </p>
        )}
      </div>
      <HubSwitch
        size="sm"
        checked={status.hearing}
        busy={pending && status.active}
        disabled={hearingUnavailable}
        label={text.hearMyself}
        description={inCall ? text.hearMyselfInCall : text.hearMyselfHint}
        onCheckedChange={onHearingChange}
      />
      {errorCode !== null && (
        <p data-scope="voice-settings" data-part="error" role="alert"
          className="hub-has-scope hub-scope-voice-settings hub-has-part hub-part-error"
        >
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </div>
  );
}

/**
 * The voice section's microphone test: it starts when the section appears
 * and stops when it goes, in a voice channel or a DM call or out of them
 * (`scopedVoiceMicTest.ts`), and reads the stores the controls need.
 */
export function ScopedVoiceMicTestPanel() {
  const status = useScopedVoiceMicTestStore((state) => state.status);
  const pending = useScopedVoiceMicTestStore((state) => state.pending);
  const errorCode = useScopedVoiceMicTestStore((state) => state.errorCode);
  const sensitivityReady = useScopedVoiceStore((state) => state.voice !== null);
  const muted = useScopedVoiceStore((state) => state.voice?.channel?.muted === true);
  const sensitivity = useShownInputSensitivity();
  const sensitivityErrorCode = useScopedVoiceSensitivityStore((state) => state.errorCode);

  const phase = useAppLockPhase();
  useEffect(() => {
    const controller = scopedVoiceMicTestController;
    function sync() {
      if (phase === "open" && document.visibilityState === "visible") void controller.open();
      else controller.close();
    }
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      controller.close();
    };
  }, [phase]);

  return (
    <ScopedVoiceMicTestControls
      meter={<ScopedVoiceMicLevel sensitivity={sensitivity} />}
      status={status}
      pending={pending}
      errorCode={errorCode}
      sensitivity={sensitivity}
      sensitivityErrorCode={sensitivityErrorCode}
      sensitivityReady={sensitivityReady}
      muted={muted}
      onSensitivityChange={(percent) => scopedVoiceSensitivitySender.set(percent, false)}
      onSensitivityCommit={(percent) => scopedVoiceSensitivitySender.set(percent, true)}
      onHearingChange={(hearing) => void scopedVoiceMicTestController.refresh(hearing)}
      onRetry={() => void scopedVoiceMicTestController.refresh(status.hearing)}
    />
  );
}
