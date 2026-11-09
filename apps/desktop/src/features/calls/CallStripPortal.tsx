import { useLocation } from "react-router";
import { StageNoticeSlot, useNavColumnCollapsed } from "../../app/shell/RegionSlots";
import { useStageNotices } from "../../app/shell/StageFrame";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useVoiceWindowVisible } from "../workspaces/state/visibleVoiceWindows";
import { CallStrip } from "./CallStrip";
import { callStripShown } from "./callStripPlacement";
import { useCallStrip } from "./useCallStrip";
import { useScreenShareStartNotice } from "./useScreenShareStartNotice";

/** The desktop's call strip over the stage; a phone shows its own in the voice bar. */
export function CallStripPortal() {
  return isMobileRuntime() ? null : <DesktopCallStrip />;
}

function DesktopCallStrip() {
  const model = useCallStrip(), { pathname } = useLocation(), navHidden = useNavColumnCollapsed();
  const ownWindow = useVoiceWindowVisible(model?.scope.kind === "scoped" ? model.scope : null);
  const shown = model !== null && callStripShown(pathname, model, navHidden, ownWindow);
  useScreenShareStartNotice(model);
  useStageNotices(shown);
  return shown && model !== null && <StageNoticeSlot><CallStrip model={model} /></StageNoticeSlot>;
}
