// Aperture's onboarding stage (design-system 4.3.1 "Onboarding stage"): the
// frame colour, and one large lens onto the onboarding place -- a brushed
// metal ring around graphite glass, the place sharp inside, framed as the
// portal frames it and drifting over 44 s (ambient). The lens is 520 px
// centred at (0.70 W, 0.50 H) at 1440 x 900 and 400 px at (0.74 W, 0.50 H)
// at 1060 x 720, where the card overlaps its start edge (the skin places
// it). The card sits on the start side.

import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { placeFramings } from "../art/renderPlace";
import { REF } from "../portal/curves";
import { FittedAperture } from "./aperture";

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  const framings = placeFramings(place);
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      >
        <span data-scope="onboarding-stage" data-part="lens"
          className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-lens"
        >
          <span data-scope="onboarding-stage" data-part="glass"
            className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-glass"
          >
            <FittedAperture
              place={place}
              drift
              framing={(w) => ({ width: (framings.portal.W * w * 2.6) / REF.w, f: framings.portal.f })}
            />
          </span>
        </span>
      </div>
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
