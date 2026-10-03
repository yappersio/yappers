// Pixel City's onboarding stage (design-system 4.5.1 "Onboarding stage"):
// the onboarding place filling the stage -- an artwork as its picture, a
// generated place as its pixel scene of about 160 cells across, each a whole
// number of device pixels -- with pixel clouds stepping over it (ambient).
// The card sits on it, centred.

import { useRef, type CSSProperties } from "react";

import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { CLOUD_ROWS } from "../art/sprites";
import { PixelSprite } from "./PixelSprite";
import { PlaceScene } from "./PlaceScene";
import { BAR_CLOUDS, CLOUD_ENTER_PAST, CLOUD_LEAVE_AT, CLOUD_STEPS, cloudPose } from "./skyline";

const STAGE_COLUMNS = 160;
const CLOUD_PALETTE = { H: "#fffdf0", C: "#fbefcc", S: "#c9ddee" };
/** The clouds cross this far (the stage's width is the window's; the loop only needs a long enough run). */
const CROSSING_PX = 1920;

function StageClouds() {
  const clouds = useRef<HTMLSpanElement>(null);
  useAmbientLoop("scene", clouds, (element) =>
    [...element.children].map((cloud, index) => {
      const spec = BAR_CLOUDS[index];
      return cloud.animate(
        [{ transform: `translateX(${CROSSING_PX + CLOUD_ENTER_PAST}px)` }, { transform: `translateX(${CLOUD_LEAVE_AT}px)` }],
        { duration: spec.seconds * 1000, delay: spec.delaySeconds * 1000, iterations: Infinity, easing: `steps(${CLOUD_STEPS}, jump-none)` },
      );
    }),
  );
  return (
    <span ref={clouds} data-scope="onboarding-stage" data-part="clouds"
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-clouds"
    >
      {BAR_CLOUDS.map((cloud, index) => (
        <span
          key={index}
          data-scope="onboarding-stage"
          data-part="cloud"
          style={
            {
              "--_y": `${cloud.y * 2}px`,
              transform: `translateX(${cloudPose(CROSSING_PX + CLOUD_ENTER_PAST, CLOUD_LEAVE_AT, cloud.seconds, cloud.delaySeconds)}px)`,
            } as CSSProperties
          }
          className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-cloud"
        >
          <PixelSprite sprite={{ rows: CLOUD_ROWS[cloud.kind], palette: CLOUD_PALETTE }} unit={2} />
        </span>
      ))}
    </span>
  );
}

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      >
        <PlaceScene place={place} columns={STAGE_COLUMNS} scope="onboarding-stage" part="place" />
        <StageClouds />
      </div>
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
