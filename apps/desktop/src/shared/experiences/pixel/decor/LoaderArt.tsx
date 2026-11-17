import type { CSSProperties } from "react";

/** The pixel link's cells between its two blocks, lit one after another. */
const PIXEL_CELLS = 8;

/** `--i`, a moving part's index, which the skin turns into its stagger and rest frame. */
function indexed(index: number): CSSProperties {
  return { "--i": index } as CSSProperties;
}

/** Pixel City: a pixel link forms between two blocks, stepped on the grid. */
export function LoaderArt() {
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
