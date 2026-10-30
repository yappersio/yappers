import source from "./art/logo-1bit.svg?raw";

// Approved optical contours stay in the SVG; inline geometry is inspectable by shell audits.
export const logoSymbols = Object.fromEntries([...source.matchAll(
  /<symbol id="([^"]+)"[^>]*>([\s\S]*?)<\/symbol>/g,
)].map(([, id, body]) => [id, body]));

export function BrandMark({ size = 24 }: { size?: number }) {
  const grid = size <= 16 ? 16 : size <= 24 ? 24 : 32;
  // One grid row balances the bird’s raised crown and low tail in its optical box.
  return <svg data-scope="brand-bird" data-part="root" data-kind="1bit"
    className="hub-scope-brand-bird hub-part-root" width={size} height={size}
    viewBox={`0 1 ${grid} ${grid}`} shapeRendering="crispEdges" aria-hidden="true">
    <g className="hub-logo-bird" dangerouslySetInnerHTML={{ __html: logoSymbols[`bird${grid}`] }} />
  </svg>;
}
