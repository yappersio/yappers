// Default onboarding stage (design-system 2.7, 10.13): the pre-product
// frame's backdrop in the look's window colour, with the card centred on it.
// A pack draws its onboarding place behind the card.

import type { OnboardingStageProps } from "../../../shared/theme/decorSlots";

export function OnboardingStage({ step, children }: OnboardingStageProps) {
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      />
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
