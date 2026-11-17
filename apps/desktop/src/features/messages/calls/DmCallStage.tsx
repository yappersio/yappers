import { StageNoticeSlot, useSuspendContextColumn } from "../../../app/shell/RegionSlots";
import { useStageNotices } from "../../../app/shell/StageFrame";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { CallSurface } from "../../calls/CallSurface";
import { cancelStartingDmCall } from "./dmCallActions";
import { dmCallHeldStage, dmCallWith } from "./dmCallModel";
import { usePeerName } from "./dmCallPeer";
import { dmCallStore, useDmCallStore } from "./dmCallStore";

export function DmCallStageSlot({ accountId, peerAccountId }: {
  accountId: string; peerAccountId: string;
}) {
  const call = useDmCallStore(state =>
    state.accountId === accountId ? dmCallWith(state.state, peerAccountId) : null);
  const starting = useDmCallStore(state => state.accountId === accountId && !call &&
    state.outgoing?.peerAccountId === peerAccountId ? state.outgoing : null);
  const allow = useDmCallStore(state => state.accountId === accountId ? state.allow : null);
  const held = call !== null && dmCallHeldStage(call) !== null;
  const name = usePeerName(peerAccountId);
  const { messages } = useI18n();
  useStageNotices(starting !== null);
  // A running call keeps the stage, not the side column: the DM header still opens the profile.
  useSuspendContextColumn(starting !== null);
  if (starting) return <StageNoticeSlot>
    <div className="call-starting" role="status" data-call-permission={allow ?? undefined}>
      <span dir="auto">{allow === "microphone" ? messages.calls.allowMicrophone
        : allow === "camera" ? messages.calls.allowCamera : messages.calls.callingThem(name)}</span>
      <HubButton disabled={starting.cancelled} onClick={() => cancelStartingDmCall(dmCallStore)}>
        {messages.calls.cancelCall}
      </HubButton>
    </div>
  </StageNoticeSlot>;
  return held ? <CallSurface /> : null;
}
