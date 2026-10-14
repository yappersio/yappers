// Open Sky's welcome card: the Home place behind the avatar, greeting and actions,
// with a readability scrim and the place window's glass rim. The view pans at idle.
// The static frame shows the pan at its start.

import { useCallback, useRef } from "react";

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { HERO_PAN_MS, viewPanAnimation } from "../portal/layers";
import { useWorldCanvas } from "./OnboardingStage";

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const pan = useRef<HTMLDivElement>(null);
  useWorldCanvas(canvas, place);
  const panBuild = useCallback((element: Element) => [viewPanAnimation(element, HERO_PAN_MS)], []);
  useAmbientLoop("drift", pan, panBuild);
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <div ref={pan} data-scope="home-hero" data-part="pan"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-pan"
        >
          <canvas ref={canvas} data-scope="home-hero" data-part="world"
            className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-world"
          />
        </div>
      </div>
      <div data-scope="home-hero" data-part="content"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-content"
      >
        {profile !== null && (
          <HubAvatar seed={profile.accountId} name={profile.displayName ?? ""} size="xl" />
        )}
        {children}
      </div>
    </section>
  );
}
