// The in-call control bar on a call's stage (0.0.1 test #188): mute, camera, screen share when
// this device can capture, the soundboard on a desktop (a phone's is in the strip), device
// settings and hang up, centred over the tiles, with the soundboard's playing chip above it. It reads the
// same `CallStripModel` the strip and panel use and calls their actions; it captures nothing.
// Under the strip over the chat the bar stays in place; on the large stage it floats over the
// picture and sleeps after a few seconds without pointer, touch or key activity; moving over the
// stage, pressing it or focusing the bar brings it back. Its size key enlarges the strip to the
// large stage (hiding the chat) and shrinks it back; on a phone the large stage's key is Back to
// the chat.

import { ArrowLeft, Maximize2, Mic, MicOff, Minimize2, PhoneOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { ScopedVoiceSettingsPopover } from "../scopedSpaces/ScopedVoiceSettings";
import { SoundboardCallButton } from "../soundboard/SoundboardCallButton";
import { SoundboardPlayedChip } from "../soundboard/SoundboardPlayedChip";
import { CameraIconButton } from "./CameraViews";
import { useCamera } from "./cameraHooks";
import { SharePermissionsButton } from "../screenShare/SharePermissions";
import { ShareScreenIconButton } from "./ScreenSharePanelSection";
import type { CallStripModel } from "./useCallStrip";

/** How long the bar stays after the last pointer, touch or key activity on the stage. */
const IDLE_MS = 3500;

export function CallStageBar({ model, large, onToggleSize }: {
  model: CallStripModel;
  /** The large stage (the bar floats and sleeps), not the strip over the chat. */
  large: boolean;
  /** Enlarge or shrink the call; absent where the stage is always large (the Canvas panel). */
  onToggleSize?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const camera = useCamera();
  const mobile = isMobileRuntime();
  const flagsDisabled = model.busy || model.flagsDisabled;
  const bar = useRef<HTMLDivElement>(null);
  const [idle, setIdle] = useState(false);
  useEffect(() => {
    setIdle(false);
    if (!large) return undefined;
    const root = bar.current?.closest<HTMLElement>(".call-expansion-inner");
    if (root === null || root === undefined) return undefined;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const asleep = () => {
      // A menu or a control being used keeps the bar: focus stays where the reader put it.
      if (bar.current?.contains(document.activeElement)) return;
      setIdle(true);
    };
    const arm = () => {
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(asleep, IDLE_MS);
    };
    const wake = () => {
      setIdle(false);
      arm();
    };
    const types = ["pointermove", "pointerdown", "touchstart", "keydown", "focusin"] as const;
    for (const type of types) root.addEventListener(type, wake, { passive: true });
    const focusOut = () => arm();
    root.addEventListener("focusout", focusOut);
    arm();
    return () => {
      for (const type of types) root.removeEventListener(type, wake);
      root.removeEventListener("focusout", focusOut);
      if (timer !== null) clearTimeout(timer);
    };
  }, [large]);
  return (
    <div ref={bar} data-scope="call-stage" data-part="bar" data-mobile={mobile || undefined}
      data-floating={large || undefined} data-idle={idle || undefined}
      className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-bar"
      onFocusCapture={() => setIdle(false)}
    >
      {!mobile && <SoundboardPlayedChip model={model} />}
      <div data-scope="call-stage" data-part="controls" role="group" aria-label={text.callControls}
        className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-controls"
      >
        {mobile && large && onToggleSize !== undefined && (
          <HubIconButton
            size="md"
            label={messages.calls.backToChat}
            data-call-part="back"
            icon={<ArrowLeft size={18} />}
            onClick={onToggleSize}
          />
        )}
        <HubIconButton
          size="md"
          label={text.mute}
          pressed={model.muted}
          disabled={flagsDisabled}
          data-call-part="mute"
          icon={model.muted ? <MicOff size={18} /> : <Mic size={18} />}
          onClick={() => model.toggle("mute")}
        />
        <CameraIconButton
          mayStream={model.canShare}
          disabled={model.busy || (!camera.on && !model.ready)}
        />
        <ShareScreenIconButton
          size="md"
          part="stage-share"
          canShare={model.ready}
          description={messages.screenShare.goLiveWith(model.name)}
        />
        <SharePermissionsButton nameOf={(accountId) =>
          model.people.find((person) => person.accountId === accountId)?.name
            ?? messages.people.unnamedPerson(accountId.slice(0, 4).toUpperCase())} />
        {/* On a phone too: the strip that also holds it hides while the call's own page shows. */}
        <SoundboardCallButton model={model} barSize="md" />
        <ScopedVoiceSettingsPopover part="stage-settings" />
        {onToggleSize !== undefined && !(mobile && large) && (
          <HubIconButton
            size="md"
            label={large ? messages.calls.shrinkCall : messages.calls.enlargeCall}
            data-call-part="size"
            data-call-size={large ? "large" : "strip"}
            icon={large ? <Minimize2 size={18} /> : <Maximize2 size={18} />}
            onClick={onToggleSize}
          />
        )}
        <HubIconButton
          size="md"
          tone="danger"
          label={model.leaveLabel}
          disabled={model.busy}
          data-call-part="leave"
          icon={<PhoneOff size={18} />}
          onClick={model.leave}
        />
      </div>
    </div>
  );
}
