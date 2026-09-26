// Night Transit onboarding stage (design-system 4.2.1): the onboarding place
// (the Tokyo artwork) in the blue-hour grade, framed around (0.6, 0.5), its
// aircraft beacons blinking and one light trail at a time crossing it, under
// the static vignette; the card sits on it.

import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { NightPlace } from "./WorldBackdrop";

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}>
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true">
        <NightPlace place={place} use="onboarding" live trails />
      </div>
      <div data-scope="onboarding-stage" data-part="content">
        {children}
      </div>
    </div>
  );
}
