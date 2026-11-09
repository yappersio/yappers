import type { CSSProperties } from "react";

import type { ExperienceId } from "../theme/experiences";
import { useAppearance } from "../theme/useAppearance";
import { useDocumentMotionPause } from "../ui/motion/useDocumentMotionPause";

/** The pixel link's cells between its two blocks, lit one after another. */
const PIXEL_CELLS = 8;
/** Horizon's particles; each drifts the same path, a third of a cycle apart. */
const HORIZON_PARTICLES = 3;
/** Relay's packets between its three nodes. */
const RELAY_PACKETS = 3;
/** Night Transit's stations on the line, and when the train passes each (s, before the cycle). */
const NIGHT_STATIONS = [
  { x: 20, delay: -2.462 },
  { x: 80, delay: -1.484 },
  { x: 140, delay: -0.505 },
];
/** Aperture's blades around the iris. */
const LENS_BLADES = 6;

/**
 * Connecting to the P2P network (batch 3, C27): one 160 x 40 motif per
 * experience, fed by the network's real state through its callers. Pixel City
 * forms a pixel link between two blocks, stepped on the grid; Horizon drifts
 * light particles along a path to the rim; Relay runs packets between nodes;
 * Night Transit runs a train along its line; Open Sky flies a dot along a
 * dotted flight arc under a drifting cloud; Aperture turns its blades. The
 * motion is CSS only, on transform and opacity (no React state per frame),
 * paused while the window is hidden and frozen at a rest frame under
 * `:root[data-hub-motion="reduced"]` (the system setting or the app's own).
 * `label` names it for assistive technology; `caption`, a few words, shows
 * only where it adds meaning (while the network starts).
 */
export function NetworkLoader({ label, caption = null }: { label: string; caption?: string | null }) {
  const { effective } = useAppearance();
  const paused = useDocumentMotionPause();
  return (
    <div data-scope="network-loader" data-part="root" role="status" aria-label={label}
      data-look={effective.experience} data-motion-paused={paused ? "hidden" : "visible"}
      className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-root"
    >
      <svg data-scope="network-loader" data-part="art" viewBox="0 0 160 40" aria-hidden="true"
        focusable="false" shapeRendering={effective.experience === "pixel" ? "crispEdges" : undefined}
        className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-art"
      >
        <LoaderArt look={effective.experience} />
      </svg>
      {caption !== null && (
        <p data-scope="network-loader" data-part="caption" data-type="caption" aria-hidden="true"
          className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-caption"
        >
          {caption}
        </p>
      )}
    </div>
  );
}

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number, extra?: Record<string, string>): CSSProperties {
  return { "--i": index, ...extra } as CSSProperties;
}

function LoaderArt({ look }: { look: ExperienceId }) {
  if (look === "pixel") {
    return (
      <>
        <rect data-part="block" x="4" y="12" width="16" height="16" className="hub-has-part hub-part-block" />
        <rect data-part="block" x="140" y="12" width="16" height="16" className="hub-has-part hub-part-block" />
        {Array.from({ length: PIXEL_CELLS }, (_, index) => (
          <rect key={index} data-part="cell" x={26 + index * 14} y={16 + Math.floor(index / 3) * 4}
            width="8" height="4" style={indexed(index)} className="hub-has-part hub-part-cell"
          />
        ))}
        <rect data-part="block-lit" x="144" y="16" width="8" height="8" className="hub-has-part hub-part-block-lit" />
      </>
    );
  }
  if (look === "horizon") {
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
  if (look === "relay") {
    return (
      <>
        <path data-part="link" d="M 16 20 H 144" className="hub-has-part hub-part-link" />
        {[6, 75, 144].map((x) => (
          <rect key={x} data-part="node" x={x} y="15" width="10" height="10" className="hub-has-part hub-part-node" />
        ))}
        {Array.from({ length: RELAY_PACKETS }, (_, index) => (
          <rect key={index} data-part="packet" x="16" y="18" width="8" height="4" style={indexed(index)}
            className="hub-has-part hub-part-packet"
          />
        ))}
      </>
    );
  }
  if (look === "night") {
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
  if (look === "sky") {
    // x moves linearly while y eases out and back (half the period, alternating): the arc's quadratic.
    return (
      <>
        <path data-part="flight" d="M 8 34 Q 80 -4 152 34" className="hub-has-part hub-part-flight" />
        <g data-part="cloud" className="hub-has-part hub-part-cloud">
          <path d="M 98 14 a 5 5 0 0 1 9 -3 a 6 6 0 0 1 11 2 a 4 4 0 0 1 0 8 h -19 a 4 4 0 0 1 -1 -7 z" />
        </g>
        <g data-part="fly" className="hub-has-part hub-part-fly">
          <circle data-part="plane" cx="8" cy="34" r="2.5" className="hub-has-part hub-part-plane" />
        </g>
      </>
    );
  }
  if (look === "terminal") {
    // A command line: a prompt, a ruled row and a block cursor stepping across it.
    return (
      <>
        <rect data-part="frame" x="4" y="4" width="152" height="32" className="hub-has-part hub-part-frame" />
        <path data-part="prompt" d="M 14 14 L 22 20 L 14 26" className="hub-has-part hub-part-prompt" />
        <path data-part="line" d="M 30 20 H 146" className="hub-has-part hub-part-line" />
        <rect data-part="cursor" x="30" y="13" width="10" height="14" className="hub-has-part hub-part-cursor" />
      </>
    );
  }
  // Aperture: six blades around an iris that opens and closes as they turn.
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
