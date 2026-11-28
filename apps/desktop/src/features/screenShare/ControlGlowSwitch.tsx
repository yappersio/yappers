// "Show a glow while someone controls" in Settings > Voice > streams: the sharer's soft border
// around a controlled monitor. On by default; off keeps the corner Stop pill, which cannot be
// removed while control is active. The control dialog offers the same setting.

import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { glowStore, useControlGlow } from "./controlStore";

export function ControlGlowSwitch() {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const glow = useControlGlow();
  return (
    <div data-scope="control-glow" data-part="root"
      className="hub-has-scope hub-scope-control-glow hub-has-part hub-part-root"
    >
      <HubSwitch
        checked={glow}
        label={text.controlGlow}
        description={text.controlGlowHint}
        onCheckedChange={(on) => glowStore.set(on)}
      />
    </div>
  );
}
