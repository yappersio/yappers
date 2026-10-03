// The globe's limb and its glint (design-system 4.4 "Backdrop"; the mockup's
// `.limb` and `.glint-layer`), shared by the shell's world, the onboarding
// stage and the Home hero. The limb is a static SVG over a window `width`
// wide: the earth shade, the haze, the air, the glow and the sun-coloured
// horizon line (its colours are the skin's). The glint is one small sprite
// holding the two dashes, turned about the globe's pivot on the compositor
// (an ambient loop), so the light runs along the limb; its static frame is
// where the loop starts.

import { useId, useRef } from "react";

import { useAmbientLoop, type AmbientLayer } from "../../../ui/motion/ambientPolicy";
import {
  GLINT_DASHES,
  GLINT_DELAY_MS,
  GLINT_PERIOD_MS,
  LIMB_SHADE_BOTTOM,
  glintArc,
  glintKeyframes,
  limbPath,
  limbShadePath,
} from "../geometry";

export function Limb({ width, shade = true }: { width: number; shade?: boolean }) {
  const id = useId();
  const d = limbPath(width);
  const earth = `${id}-earth`;
  const blur = `${id}-blur`;
  const haze = `${id}-haze`;
  return (
    <svg
      data-scope="horizon-world"
      data-part="limb"
      viewBox={`0 0 ${width} ${LIMB_SHADE_BOTTOM}`}
      width={width}
      height={LIMB_SHADE_BOTTOM}
      focusable="false"
      className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-limb"
    >
      <defs>
        <linearGradient id={earth} x1="0" y1="50" x2="0" y2="150" gradientUnits="userSpaceOnUse">
          <stop data-part="shade-0" offset="0"
            className="hub-has-part hub-part-shade-0"
          />
          <stop data-part="shade-1" offset="0.55"
            className="hub-has-part hub-part-shade-1"
          />
          <stop data-part="shade-2" offset="1"
            className="hub-has-part hub-part-shade-2"
          />
        </linearGradient>
        <filter id={blur} x="-10%" y="-200%" width="120%" height="500%">
          <feGaussianBlur stdDeviation="2.4" />
        </filter>
        <filter id={haze} x="-10%" y="-300%" width="120%" height="700%">
          <feGaussianBlur stdDeviation="9" />
        </filter>
      </defs>
      {shade && <path data-part="shade" d={limbShadePath(width)} fill={`url(#${earth})`}
        className="hub-has-part hub-part-shade"
      />}
      <path data-part="haze" d={d} filter={`url(#${haze})`}
        className="hub-has-part hub-part-haze"
      />
      <path data-part="air" d={d} filter={`url(#${blur})`}
        className="hub-has-part hub-part-air"
      />
      <path data-part="glow" d={d} filter={`url(#${blur})`}
        className="hub-has-part hub-part-glow"
      />
      <path data-part="line" d={d}
        className="hub-has-part hub-part-line"
      />
    </svg>
  );
}

/** Mount with `key={width}`: a new width builds the loop again. */
export function Glint({ width, layer }: { width: number; layer: AmbientLayer }) {
  const sprite = useRef<HTMLDivElement>(null);
  useAmbientLoop(layer, sprite, (element) => [
    element.animate(glintKeyframes(width), {
      duration: GLINT_PERIOD_MS,
      delay: GLINT_DELAY_MS,
      iterations: Infinity,
      easing: "linear",
    }),
  ]);
  return (
    <div ref={sprite} data-scope="horizon-world" data-part="glint"
      className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-glint"
    >
      <svg
        viewBox={`${width / 2 - 10} 40 ${GLINT_DASHES.wide + 20} 30`}
        width={GLINT_DASHES.wide + 20}
        height={30}
        focusable="false"
      >
        <path data-part="glint-wide" d={glintArc(width, GLINT_DASHES.wide)}
          className="hub-has-part hub-part-glint-wide"
        />
        <path data-part="glint-line" d={glintArc(width, GLINT_DASHES.thin)}
          className="hub-has-part hub-part-glint-line"
        />
      </svg>
    </div>
  );
}
