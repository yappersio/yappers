import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";
import { ScopedNewMemberWaitSetting } from "./ScopedPacingSettings";

export function ScopedJoiningSettings({ spaceId }: { spaceId: string }) {
  return (
    <>
      <ScopedJoinPolicyControls spaceId={spaceId} />
      <ScopedNewMemberWaitSetting spaceId={spaceId} />
    </>
  );
}
