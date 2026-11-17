import type { CSSProperties } from "react";

/** Relay's packets between its three nodes. */
const RELAY_PACKETS = 3;

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number): CSSProperties {
  return { "--i": index } as CSSProperties;
}

/** Relay: packets run between nodes. */
export function LoaderArt() {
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
