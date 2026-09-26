// Open Sky's Home hero (design-system 4.1.1): a wide window onto your Home
// place (100 % x 220, radius 22, the fisheye highlight and rim of the place
// windows), its view panning over 60 s (ambient), and on the paper below it
// your avatar, your name and the route's actions -- never over the art.
// The static frame shows the pan at its start.

import { useCallback, useRef } from "react";

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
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
    <section data-scope="home-hero" data-part="root">
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true">
        <div ref={pan} data-scope="home-hero" data-part="pan">
          <canvas ref={canvas} data-scope="home-hero" data-part="world" />
        </div>
      </div>
      <div data-scope="home-hero" data-part="content">
        {profile !== null && (
          <>
            <HubAvatar seed={profile.accountId} name={profile.displayName ?? ""} size="xl" />
            {profile.displayName !== null && (
              <p data-scope="home-hero" data-part="name" data-type="page-title" lang={userTextLang(profile.displayName)}>
                {profile.displayName}
              </p>
            )}
          </>
        )}
        {children}
      </div>
    </section>
  );
}
