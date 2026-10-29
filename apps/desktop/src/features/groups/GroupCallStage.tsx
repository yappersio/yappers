import { CallSurface } from "../../shared/ui/media/CallSurface";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
export function GroupCallStage({ groupId }: { groupId: string }) {
  const joined = useScopedVoiceStore(state => state.voice?.channel?.spaceId === groupId);
  return joined ? <CallSurface /> : null;
}
