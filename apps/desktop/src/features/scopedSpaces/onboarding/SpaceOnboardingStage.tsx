// The stage a member who owes the Space's onboarding sees in place of its channels: the steps, and
// on the last one the acceptance. The Space turns the acceptance away (`scoped_rejected`) when its
// onboarding changed or was turned off meanwhile; the status is then read again and the steps
// start over from the new ones, or the channels open if there are none.

import { useCallback } from "react";

import { scopedAcceptSpaceOnboarding, type ScopedOnboarding } from "../../../bridge/scopedOnboardingBridge";
import type { ScopedSpaceAvatarSummary } from "../../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";

import { SpaceOnboardingView, type OnboardingFinishResult } from "./SpaceOnboardingView";

export function SpaceOnboardingStage({
  spaceId,
  spaceName,
  avatar,
  onboarding,
  onChanged,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  onboarding: ScopedOnboarding;
  /** Reads the Space's onboarding status again. */
  onChanged(): Promise<unknown>;
}) {
  const { requiredVersion } = onboarding;
  const finish = useCallback(
    async (answers: number[][]): Promise<OnboardingFinishResult> => {
      try {
        await scopedAcceptSpaceOnboarding(spaceId, requiredVersion, answers);
      } catch (error) {
        const errorCode = commandErrorCode(error);
        const changed = errorCode === "scoped_rejected";
        if (changed) await onChanged();
        return { ok: false, errorCode, changed };
      }
      await onChanged();
      return { ok: true };
    },
    [onChanged, requiredVersion, spaceId],
  );

  return (
    <div className="space-onboarding-stage">
      <SpaceOnboardingView
        spaceId={spaceId}
        spaceName={spaceName}
        avatar={avatar}
        content={onboarding}
        identity={`${onboarding.operationId}:${requiredVersion}`}
        onFinish={finish}
      />
    </div>
  );
}
