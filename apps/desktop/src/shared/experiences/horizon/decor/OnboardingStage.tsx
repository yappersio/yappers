// Horizon's onboarding stage (design-system 4.4.1): the Tokyo environment
// framed so its horizon sits on the arc's apex at 0.62 of the window's height
// (0.66 below 900 px), the globe's limb over it and the glint running along
// it (ambient `scene`), the card floating over the environment on the smoked
// glass. Under `low`, `off` and reduced motion it is the static frame.

import { useEffect, useRef, useSyncExternalStore, type CSSProperties } from "react";
import { useStore } from "zustand";

import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { textures } from "../../../ui/portal/textureCache";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { APEX_Y } from "../geometry";
import { paintWorld } from "../world";
import { Glint, Limb } from "./Limb";
import { useHorizonWorld } from "./useWorld";

/** Where the stage puts its horizon, as a fraction of the window's height (4.4.1). */
function onboardingApex(height: number): number {
  return Math.round(height * (height < 900 ? 0.66 : 0.62));
}

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const forced = useStore(appliedAppearanceStore, (state) => state.env.forcedColors);
  const { height } = useSyncExternalStore(
    windowSizeStore.subscribe,
    windowSizeStore.getSnapshot,
    windowSizeStore.getSnapshot,
  );
  const apexY = onboardingApex(height);
  const world = useHorizonWorld(place, apexY);
  useEffect(() => {
    const element = canvas.current;
    if (element !== null && world.key !== null) void paintWorld(element, world.key, textures);
  }, [world.key]);
  const shift = { "--horizon-stage-shift": `${apexY - APEX_Y}px` } as CSSProperties;
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true" style={shift}
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      >
        <canvas ref={canvas} data-scope="onboarding-stage" data-part="world"
          className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-world"
        />
        <div data-scope="horizon-world" data-part="atmo"
          className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-atmo"
        />
        <div data-scope="onboarding-stage" data-part="horizon"
          className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-horizon"
        >
          <Limb width={world.width} shade={false} />
          {!forced && <Glint key={world.width} width={world.width} layer="scene" />}
        </div>
      </div>
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
