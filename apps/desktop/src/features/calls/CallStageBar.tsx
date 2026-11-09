// The in-call control bar on a call's stage (0.0.1 test #188): mute, camera, screen share when
// this device can capture, device settings and hang up, centred over the tiles. It reads the
// same `CallStripModel` the strip and panel use and calls their actions; it captures nothing.
// On a desktop the bar fades in on hover or keyboard focus; on a phone it stays visible.

import { Mic, MicOff, PhoneOff } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { ScopedVoiceSettingsPopover } from "../scopedSpaces/ScopedVoiceSettings";
import { CameraIconButton } from "./CameraViews";
import { useCamera } from "./cameraHooks";
import { ShareScreenIconButton } from "./ScreenSharePanelSection";
import type { CallStripModel } from "./useCallStrip";

export function CallStageBar({ model }: { model: CallStripModel }) {
  const { messages } = useI18n();
  const text = messages.voice;
  const camera = useCamera();
  const mobile = isMobileRuntime();
  const flagsDisabled = model.busy || model.flagsDisabled;
  return (
    <div data-scope="call-stage" data-part="bar" data-mobile={mobile || undefined}
      className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-bar"
    >
      <div data-scope="call-stage" data-part="controls" role="group" aria-label={text.callControls}
        className="hub-has-scope hub-scope-call-stage hub-has-part hub-part-controls"
      >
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
