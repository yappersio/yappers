import type { CSSProperties } from "react";

/** Horizon's particles; each drifts the same path, a third of a cycle apart. */
const HORIZON_PARTICLES = 3;

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number): CSSProperties {
  return { "--i": index } as CSSProperties;
}

/** Horizon: light particles drift along a path to the rim. */
export function LoaderArt() {
  // x moves linearly while y eases in, so each particle follows the guide's quadratic exactly.
  return (
    <>
      <path data-part="guide" d="M 12 8 Q 70 8 128 28" className="hub-has-part hub-part-guide" />
      <path data-part="rim" d="M 0 38 Q 80 22 160 38" className="hub-has-part hub-part-rim" />
      <path data-part="rim-glow" d="M 96 32 Q 128 27 160 31" className="hub-has-part hub-part-rim-glow" />
      {Array.from({ length: HORIZON_PARTICLES }, (_, index) => (
        <g key={index} data-part="drift" style={indexed(index)} className="hub-has-part hub-part-drift">
          <circle data-part="particle" cx="12" cy="8" r="2" className="hub-has-part hub-part-particle" />
        </g>
      ))}
    </>
  );
}
