// Relay's onboarding stage (design-system 4.6.1 "Onboarding stage"): a black
// stage with a poster panel of the onboarding place in full colour on the end
// side (560 x 860 from x 880 at 1440 x 900; 400 x 680 at 1060 x 720), the
// vertical tag "PEOPLE CONNECT DIRECTLY" and a seeded barcode along its start
// edge, the lime sweep line crossing the poster every 7 s (ambient), and
// static scanlines and grain. The card sits on the start side.

import { useRef } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { markedWord } from "../catalogParts";
import { SWEEP_KEYS, SWEEP_MS } from "../portal/curves";
import { PlaceCanvas } from "./SpaceHeader";
import { Barcode, Texture } from "./Texture";

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  const { messages } = useI18n();
  const tag = markedWord(messages.experienceRelay.doors.tag);
  const sweep = useRef<HTMLSpanElement>(null);
  useAmbientLoop("scene", sweep, (element) => [
    element.animate(
      SWEEP_KEYS.map((key) => ({ offset: key.at, transform: `translateY(${key.y * 100}%)`, opacity: key.opacity })),
      { duration: SWEEP_MS, iterations: Infinity },
    ),
  ]);
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      >
        <div data-scope="onboarding-stage" data-part="poster"
          className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-poster"
        >
          <PlaceCanvas place={place} part="poster-art" />
          <span data-scope="onboarding-stage" data-part="scanlines"
            className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-scanlines"
          />
          <span ref={sweep} data-scope="onboarding-stage" data-part="sweep"
            className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-sweep"
          />
          <div data-scope="onboarding-stage" data-part="edge"
            className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-edge"
          >
            <span data-scope="onboarding-stage" data-part="tag"
              className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-tag"
            >
              {tag[0]}
              <b>{tag[1]}</b>
              {tag[2]}
            </span>
            <Barcode seed="relay-onboarding" width={58} height={16} />
          </div>
        </div>
        <Texture kind="grain" />
      </div>
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
