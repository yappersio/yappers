import { useI18n } from "../../i18n/I18nProvider";
import { canOpenAppSettings, openAppSettings } from "../../shared/platform/appSettings";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { useDmCallStore } from "../messages/calls/dmCallStore";
import { ScopedVoiceSettings } from "../scopedSpaces/ScopedVoiceSettings";
import { scopedVoiceDeviceFeedbackElements } from "../scopedSpaces/useScopedVoiceDeviceFeedback";
import { retryScopedVoiceMedia } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import {
  callAudioNoticeState, callAudioNoticeText, type CallAudioNoticeState,
} from "./callAudioNoticeModel";
import type { CallStripModel } from "./useCallStrip";

/**
 * The call's own word that its audio does not run (`callAudioNoticeModel.ts`): on the call surface
 * and on the call strip over other pages, in the look's one notice frame, until the devices run
 * again.
 * Try again opens them anew at once; Audio settings opens the device picker (or, for a refused
 * microphone, the system's privacy page).
 */
export function CallAudioNotice({ model }: { model: CallStripModel }) {
  const voice = useScopedVoiceStore(state => state.voice);
  const retrying = useScopedVoiceStore(state => state.pending === "devices");
  const dm = useDmCallStore(state => state.state);
  const input = model.scope.kind === "dm"
    ? { mediaError: dm.mediaError, deviceState: dm.deviceState }
    : { mediaError: voice?.mediaError ?? null, deviceState: voice?.deviceState ?? null };
  const notice = callAudioNoticeState(input, canOpenAppSettings());
  return notice && <CallAudioNoticeView notice={notice} retrying={retrying} />;
}

export function CallAudioNoticeView({ notice, retrying }: {
  notice: CallAudioNoticeState; retrying: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.calls;
  const actions = notice.actions.length === 0 ? undefined : <>
    {notice.actions.includes("retry") && (
      <HubButton size="sm" variant="secondary" data-call-part="audio-retry"
        state={retrying ? "busy" : "idle"}
        onClick={() => void retryScopedVoiceMedia(scopedVoiceStore)}>
        {text.audioTryAgain}
      </HubButton>
    )}
    {notice.actions.includes("system_settings") && (
      <HubButton size="sm" variant="ghost" data-call-part="audio-system-settings"
        onClick={() => openAppSettings("microphone")}>
        {messages.voice.openSettings}
      </HubButton>
    )}
    {notice.actions.includes("devices") && (
      <HubPopover label={messages.voice.settings} title={messages.voice.settings}
        ownedElements={scopedVoiceDeviceFeedbackElements}
        closeLabel={messages.voice.closeSettings}
        trigger={{
          render: props => (
            // The popover takes a plain button only; anything else ends the whole view.
            <button {...props} {...anatomyProps("button", {
              type: "button", className: "hub-button", "data-scope": "button", "data-part": "root",
              "data-variant": "ghost", "data-size": "sm", "data-call-part": "audio-settings",
            })}>
              <span {...anatomyProps("span", {
                "data-scope": "button", "data-part": "label", "data-type": "button", "data-truncate": "",
              })}>{text.audioSettings}</span>
            </button>
          ),
        }}
        renderContent={() => <ScopedVoiceSettings />} />
    )}
  </>;
  return <HubCallout tone="warning" className="call-audio-notice" data-call-audio-notice=""
    data-problem={notice.problem} role="alert" aria-label={text.audioNoticeLabel}
    actions={actions}>
    <p>{callAudioNoticeText(text, notice.problem)}</p>
    {notice.retrying && <p data-call-part="audio-retrying" role="status">{text.audioRetrying}</p>}
  </HubCallout>;
}
