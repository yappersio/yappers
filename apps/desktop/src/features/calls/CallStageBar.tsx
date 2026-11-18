// The in-call control bar on a call's stage (0.0.1 test #188): mute, camera, screen share when
// this device can capture, device settings and hang up, centred over the tiles. It reads the
// same `CallStripModel` the strip and panel use and calls their actions; it captures nothing.
// The bar floats over the picture and sleeps after a few seconds without pointer, touch or key
// activity; moving over the stage, pressing it or focusing the bar brings it back. On a phone it
// carries Back to the chat and keeps the call in the floating bar; on a desktop it folds the
// chat to the side.

import { ArrowLeft, MessageSquare, Mic, MicOff, PhoneOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { ScopedVoiceSettingsPopover } from "../scopedSpaces/ScopedVoiceSettings";
import { CameraIconButton } from "./CameraViews";
import { useCamera } from "./cameraHooks";
import { ShareScreenIconButton } from "./ScreenSharePanelSection";
import type { CallStripModel } from "./useCallStrip";

/** How long the bar stays after the last pointer, touch or key activity on the stage. */
const IDLE_MS = 3500;

export function CallStageBar({ model, showChatToggle = true, chatOpen = true,
  chatAutoFolded = false, onToggleChat }: {
  model: CallStripModel; showChatToggle?: boolean;
  /** The chat the stage shows: the reader's choice unless the layout folded it. */
  chatOpen?: boolean;
  /** The layout folded a chat the reader keeps open; the key shows folded and disabled. */
  chatAutoFolded?: boolean;
  onToggleChat?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const camera = useCamera();
  const mobile = isMobileRuntime();
  const flagsDisabled = model.busy || model.flagsDisabled;
  const bar = useRef<HTMLDivElement>(null);
  const [idle, setIdle] = useState(false);
  useEffect(() => {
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
  }, []);
  return (
    <div ref={bar} data-scope="call-stage" data-part="bar" data-mobile={mobile || undefined}
      data-idle={idle || undefined}
      className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-bar"
      onFocusCapture={() => setIdle(false)}
    >
      <div data-scope="call-stage" data-part="controls" role="group" aria-label={text.callControls}
        className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-controls"
      >
        {mobile && (
          <HubIconButton
            size="md"
            label={messages.calls.backToChat}
            data-call-part="back"
            icon={<ArrowLeft size={18} />}
            onClick={model.collapse}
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
        <ScopedVoiceSettingsPopover part="stage-settings" />
        {!mobile && showChatToggle && (
          <HubIconButton
            size="md"
            label={chatOpen ? messages.calls.hideChat : messages.calls.showChat}
            pressed={chatOpen}
            disabled={chatAutoFolded}
            data-call-part="chat"
            data-call-chat-auto-folded={chatAutoFolded || undefined}
            icon={<MessageSquare size={18} />}
            onClick={onToggleChat}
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
