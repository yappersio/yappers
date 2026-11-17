import type { CSSProperties } from "react";

/** Aperture's blades around the iris. */
const LENS_BLADES = 6;

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number): CSSProperties {
  return { "--i": index } as CSSProperties;
}

/** Aperture: six blades around an iris that opens and closes as they turn. */
export function LoaderArt() {
  return (
    <>
      <circle data-part="ring" cx="80" cy="20" r="16" className="hub-has-part hub-part-ring" />
      <path data-part="focus" d="M 44 20 H 56 M 104 20 H 116" className="hub-has-part hub-part-focus" />
      <g data-part="blades" className="hub-has-part hub-part-blades">
        {Array.from({ length: LENS_BLADES }, (_, index) => (
          <path key={index} data-part="blade" d="M 80 6 L 92.1 13 L 83 18.3 Z"
            transform={`rotate(${index * 60} 80 20)`} className="hub-has-part hub-part-blade"
          />
        ))}
      </g>
      <circle data-part="iris" cx="80" cy="20" r="4" className="hub-has-part hub-part-iris" />
    </>
  );
}
