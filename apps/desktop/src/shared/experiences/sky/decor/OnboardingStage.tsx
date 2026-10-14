// Open Sky's onboarding stage (design-system 4.1.1): the Tokyo artwork as
// the world, cropped around its focal point (0.62, 0.48) so the tower stays
// right of the card, drifting 1 to 1.03 over 120 s, with two cloud shadows
// sliding across and birds by day (ambient); the card is a cream paper sheet
// (radius 22, the dialog shadow) centred with at least 24 px around it. Under
// `low`, `off` and reduced motion it is the static frame. It bakes the
// portal's clouds at idle, so the handoff into Home finds them ready.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { OnboardingStageProps } from "../../../theme/decorSlots";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { isMobileRuntime } from "../../../platform/mobileRuntime";
import { textures } from "../../../ui/portal/textureCache";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { CLOUD_SHADOWS, bakeSkyTexturesAtIdle, drawWorldCover, driftAnimations } from "../portal/layers";
import { AmbientLoop, Flock, shadowLoops } from "./WorldBackdrop";

/**
 * Keeps `canvas` painted with the world of `place`, cropped around `focus`:
 * redrawn when the world lands or the canvas is resized (observed, never per
 * frame).
 */
export function useWorldCanvas(
  canvas: RefObject<HTMLCanvasElement | null>,
  place: PlaceRef,
  focus?: { x: number; y: number },
): void {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const world = usePlaceArt({ place, kind: "world", size: 0 });
  const key = world.status === "bitmap" ? world.key : null;
  const [box, setBox] = useState<{ width: number; height: number } | null>(null);
  useEffect(() => {
    const element = canvas.current;
    if (element === null) return undefined;
    const observer = new ResizeObserver(([entry]) => {
      const size = entry.contentBoxSize[0];
      if (size !== undefined) setBox({ width: size.inlineSize, height: size.blockSize });
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [canvas]);
  const focusX = focus?.x ?? 0.5;
  const focusY = focus?.y ?? 0.5;
  useEffect(() => {
    const element = canvas.current;
    if (element === null || key === null || box === null) return;
    drawWorldCover(element, key, textures, { width: box.width * dpr, height: box.height * dpr }, {
      dusk: false,
      focus: { x: focusX, y: focusY },
    });
  }, [box, canvas, dpr, focusX, focusY, key, look, place.kind]);
}

/** The artwork's focal point (design-system 4.1.1). */
const FOCUS = { x: 0.5, y: 0.5 } as const;

/** Two grouped phone layers; the desktop's per-bird and per-shadow loops stay on desktop. */
function PhoneAmbient({ drift, shadows }: { drift: RefObject<HTMLDivElement | null>; shadows: RefObject<HTMLDivElement | null> }) {
  useMobileAmbientLoop("drift", drift, element => driftAnimations([element], 1.03));
  useMobileAmbientLoop("decor", shadows, element => [element.animate(
    [{ transform: "translateX(-12px)", opacity: .4 }, { transform: "translateX(24px)", opacity: .7 }],
    { duration: 36_000, easing: "ease-in-out", iterations: Infinity, direction: "alternate" },
  )]);
  return null;
}

export function OnboardingStage({ step, place, children }: OnboardingStageProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const drift = useRef<HTMLDivElement>(null);
  const phoneDrift = useRef<HTMLDivElement>(null);
  const shadows = useRef<HTMLDivElement>(null);
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const forced = useStore(appliedAppearanceStore, (state) => state.env.forcedColors);
  const mobile = isMobileRuntime();
  const { width } = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);
  useWorldCanvas(canvas, place, FOCUS);
  useEffect(() => {
    if (look !== "sky-light" && look !== "sky-dark") return undefined;
    return bakeSkyTexturesAtIdle(look, dpr, textures);
  }, [dpr, look]);
  const driftBuild = useCallback((element: Element) => driftAnimations([element], 1.03), []);
  useAmbientLoop("scene", drift, driftBuild);
  return (
    <div data-scope="onboarding-stage" data-part="root" data-step={step}
      className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-root"
    >
      <div data-scope="onboarding-stage" data-part="backdrop" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-backdrop"
      >
        <div ref={mobile ? phoneDrift : drift} data-scope="world" data-part="world-layer"
          className="hub-has-scope hub-scope-world hub-has-part hub-part-world-layer"
        >
          <canvas ref={canvas} data-scope="onboarding-stage" data-part="world"
            className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-world"
          />
        </div>
        <div ref={shadows} data-scope="world" data-part="shadows"
          className="hub-has-scope hub-scope-world hub-has-part hub-part-shadows"
        >
          {CLOUD_SHADOWS.slice(0, 2).map((shadow) => (
            <i
              key={shadow.y}
              data-scope="world"
              data-part="shadow"
              style={{ top: `${shadow.y}px`, width: `${shadow.w}px`, height: `${shadow.w * 0.42}px` }}
              className="hub-has-scope hub-scope-world hub-has-part hub-part-shadow"
            />
          ))}
        </div>
        <div data-scope="world" data-part="light"
          className="hub-has-scope hub-scope-world hub-has-part hub-part-light"
        />
        {!mobile && look === "sky-light" && !forced && <Flock key={`flock-${width}`} width={width} />}
        {!forced && (mobile ? <PhoneAmbient drift={phoneDrift} shadows={shadows}/> :
          <AmbientLoop key={`shadows-${width}`} layer="decor" target={shadows} build={shadowLoops(width)} />)}
      </div>
      <div data-scope="onboarding-stage" data-part="content"
        className="hub-has-scope hub-scope-onboarding-stage hub-has-part hub-part-content"
      >
        {children}
      </div>
    </div>
  );
}
