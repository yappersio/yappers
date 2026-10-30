import { StageNoticeSlot } from "../../app/shell/RegionSlots";
import { useStageNotices } from "../../app/shell/StageFrame";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { CallStrip } from "./CallStrip";
import { useCallStrip } from "./useCallStrip";

/** The desktop's call strip over the stage; a phone shows its own in the voice bar. */
export function CallStripPortal() {
  return isMobileRuntime() ? null : <DesktopCallStrip />;
}

function DesktopCallStrip() {
  const model = useCallStrip();
  useStageNotices(model !== null);
  return model && <StageNoticeSlot><CallStrip model={model} /></StageNoticeSlot>;
}
