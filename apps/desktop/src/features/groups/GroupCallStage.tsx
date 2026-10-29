import { CallSurface } from "../calls/CallSurface";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
export function GroupCallStage({ groupId }: { groupId: string }) {
  const joined = useScopedVoiceStore(state => state.voice?.channel?.spaceId === groupId);
  return joined ? <CallSurface /> : null;
}
