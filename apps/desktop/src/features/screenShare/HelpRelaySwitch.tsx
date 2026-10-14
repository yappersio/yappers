import { useEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { loadHelpRelay, setHelpRelay, useHelpRelay, type HelpRelayState } from "./helpRelayStore";

/**
 * "Help relay streams" (T13, SS6), the switch in Settings > Voice: on by default, it lets this
 * device pass a stream it watches on to other viewers when its connection can spare it. The
 * switch shows the backend's setting and is held until that is read; a change shows at once, holds
 * the switch while it round-trips, and a refusal snaps it back and says so.
 */
export function HelpRelaySwitch() {
  const state = useHelpRelay();
  useEffect(() => {
    void loadHelpRelay();
  }, []);
  return <HelpRelaySwitchView state={state} onChange={(enabled) => void setHelpRelay(enabled)} />;
}

/** The switch itself, presentational so it renders without the store. */
export function HelpRelaySwitchView({
  state,
  onChange,
}: {
  state: HelpRelayState;
  onChange(enabled: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const busy = state.requested !== null;
  return (
    <div data-scope="help-relay" data-part="root"
      className="hub-has-scope hub-scope-help-relay hub-has-part hub-part-root"
    >
      <HubSwitch
        checked={state.requested ?? state.value ?? true}
        disabled={state.value === null}
        busy={busy}
        label={text.helpRelay}
        description={text.helpRelayHint}
        onCheckedChange={onChange}
      />
      {state.failed && (
        <p data-scope="help-relay" data-part="failed" role="alert"
          className="hub-has-scope hub-scope-help-relay hub-has-part hub-part-failed"
        >
          {text.watchFailure(state.errorCode??"screen_share_settings_unavailable")}
        </p>
      )}
    </div>
  );
}
