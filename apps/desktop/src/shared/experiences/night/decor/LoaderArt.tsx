import type { CSSProperties } from "react";

/** Night Transit's stations on the line, and when the train passes each (s, before the cycle). */
const NIGHT_STATIONS = [
  { x: 20, delay: -2.462 },
  { x: 80, delay: -1.484 },
  { x: 140, delay: -0.505 },
];

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number, extra?: Record<string, string>): CSSProperties {
  return { "--i": index, ...extra } as CSSProperties;
}

/** Night Transit: a train runs along its line. */
export function LoaderArt() {
  return (
    <>
      <path data-part="rail" d="M 0 24 H 160" className="hub-has-part hub-part-rail" />
      {NIGHT_STATIONS.map((station, index) => (
        <circle key={station.x} data-part="station" cx={station.x} cy="24" r="3.5"
          style={indexed(index, { "--pass": `${station.delay}s` })} className="hub-has-part hub-part-station"
        />
      ))}
      <g data-part="train" className="hub-has-part hub-part-train">
        <rect data-part="car" x="0" y="17" width="22" height="6" rx="3" className="hub-has-part hub-part-car" />
        <rect data-part="lamp" x="18" y="18.5" width="3" height="3" rx="1.5" className="hub-has-part hub-part-lamp" />
      </g>
    </>
  );
}
