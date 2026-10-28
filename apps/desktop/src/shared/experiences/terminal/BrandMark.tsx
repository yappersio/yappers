import logo from "./art/logo-1bit.svg?url&no-inline";

export { logo };

export function BrandMark({ size = 24 }: { size?: number }) {
  const grid = size <= 16 ? 16 : size <= 24 ? 24 : 32;
  return (
    <svg data-scope="brand-bird" data-part="root" data-kind="1bit"
      className="hub-scope-brand-bird hub-part-root" width={size} height={size}
      viewBox={`0 0 ${grid} ${grid}`} shapeRendering="crispEdges" aria-hidden="true" focusable="false">
      <use href={`${logo}#bird${grid}`} width={grid} height={grid} />
    </svg>
  );
}
