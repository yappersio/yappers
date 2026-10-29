import { StageNoticeSlot } from "../../app/shell/RegionSlots";
import { useStageNotices } from "../../app/shell/StageFrame";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { CallStrip } from "../../shared/ui/media/CallStrip";
import { useCallStrip } from "./useCallStrip";

export function CallStripPortal() {
  const model = useCallStrip();
  const shown = model !== null && !isMobileRuntime();
  useStageNotices(shown);
  return shown ? <StageNoticeSlot><CallStrip model={model} /></StageNoticeSlot> : null;
}
