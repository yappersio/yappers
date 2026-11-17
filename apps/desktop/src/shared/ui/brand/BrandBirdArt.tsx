import { useId, useRef, type CSSProperties } from "react";

import { useLogoMotion } from "./useLogoMotion";

// Rest-pose painted bounds: vector (8,22)-(124,118), pixel (0,2)-(16,16).
// The vector bird is centred optically, not by its box (0.0.1 test #103): its round body sits
// left of the box and its thin beak reaches right, so the view centres 5 units right of and
// 3 above the box's centre (61, 73), with room for the beak's tip. The pixel bird's grid keeps
// its box centre.
const VECTOR_VIEWBOX = "-2 20.5 126 105";
const PIXEL_VIEWBOX = "0 1 16 16";

interface BrandBirdArtProps {
  size?: number;
  mode?: "brand" | "typing";
  typing?: boolean;
}

interface VectorBrandBirdProps extends BrandBirdArtProps {
  /** Night's four stars twinkle. */
  stars?: boolean;
  /** Horizon's upper-left rim glints. */
  glint?: boolean;
}

/** The shared vector bird; a pack may ask for the stars or the rim glint. */
export function VectorBrandBird({
  size = 26, mode = "brand", typing = false, stars = false, glint = false,
}: VectorBrandBirdProps) {
  const id = useId();
  const root = useRef<SVGSVGElement>(null);
  const jitter = [...id].reduce((n, ch) => (n * 31 + ch.charCodeAt(0)) >>> 0, 0) % 1_000 / 1_000;
  const motion = useLogoMotion(root, mode, typing, { jitter, stars, glint });
  const style = {
    "--hub-logo-grad-d": `url(#hub-logo-gd-${id})`,
    "--hub-logo-grad-v": `url(#hub-logo-gv-${id})`,
  } as CSSProperties;
  return (
    <svg ref={root} data-scope="brand-bird" data-part="root" data-mode={mode}
      data-kind="vector"
      data-typing={motion.state.typing && !motion.reduced ? "" : undefined}
      data-notifying={motion.state.notifying && !motion.reduced ? "" : undefined}
      data-reduced={motion.reduced ? "" : undefined} data-hidden={motion.hidden ? "" : undefined}
      className="hub-has-scope hub-scope-brand-bird hub-has-part hub-part-root"
      width={size} height={size} viewBox={VECTOR_VIEWBOX}
      aria-hidden="true" focusable="false" style={style}
      onAnimationIteration={(event) => motion.iteration(event.animationName)}
    >
      <defs>
        <linearGradient id={"hub-logo-gd-" + id} x1="0.85" y1="0.1" x2="0.15" y2="0.95">
          <stop offset="0" className="hub-logo-s0" />
          <stop offset="0.55" className="hub-logo-s1" />
          <stop offset="1" className="hub-logo-s2" />
        </linearGradient>
        <linearGradient id={"hub-logo-gv-" + id} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" className="hub-logo-s0" />
          <stop offset="0.55" className="hub-logo-s1" />
          <stop offset="1" className="hub-logo-s2" />
        </linearGradient>
        <filter id={"hub-logo-glow-" + id} x="-20%" y="-20%" width="140%" height="140%">
          <feGaussianBlur stdDeviation="1.2" result="b" />
          <feMerge>
            <feMergeNode in="b" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
        <mask id={"hub-logo-eye-" + id} maskUnits="userSpaceOnUse" x="-20" y="-20" width="170" height="170">
          <rect x="-20" y="-20" width="170" height="170" fill="#fff" />
          <circle className="hub-logo-eye" cx="76" cy="48" r="6" fill="#000" />
        </mask>
      </defs>
      <g className="hub-logo-rise">
        <g className="hub-logo-fall">
          <g className="hub-logo-bird">
            <g className="hub-logo-chirp-up">
              <g className="hub-logo-open-up">
                <path className="hub-logo-beak hub-logo-up" d="M124 50L85.07 37.18L91.19 59.37Z" />
              </g>
            </g>
            <g className="hub-logo-chirp-low">
              <g className="hub-logo-open-low">
                <path className="hub-logo-beak hub-logo-low" d="M118 66L90.89 74.06L92.1 60.11Z" />
              </g>
            </g>
            <path className="hub-logo-body" mask={`url(#hub-logo-eye-${id})`} d="M18.39 67.57C21.17 87.37 14 104 8 118Q28 108 43.02 99.09A40 40 0 1 0 18.39 67.57Z" />
            <g className="hub-logo-stars">
              <path className="hub-logo-star" style={{ transformOrigin: "40px 50px" }} d="M40 44Q40 50 46 50Q40 50 40 56Q40 50 34 50Q40 50 40 44Z" />
              <path className="hub-logo-star" style={{ transformOrigin: "31px 75px" }} d="M31 71.2Q31 75 34.8 75Q31 75 31 78.8Q31 75 27.2 75Q31 75 31 71.2Z" />
              <path className="hub-logo-star" style={{ transformOrigin: "55px 87px" }} d="M55 82.8Q55 87 59.2 87Q55 87 55 91.2Q55 87 50.8 87Q55 87 55 82.8Z" />
              <path className="hub-logo-star" style={{ transformOrigin: "70px 70px" }} d="M70 67.2Q70 70 72.8 70Q70 70 70 72.8Q70 70 67.2 70Q70 70 70 67.2Z" />
            </g>
            <g className="hub-logo-rim" filter={`url(#hub-logo-glow-${id})`}>
              <path className="hub-logo-rim-base" d="M21.42 54.22A37.4 37.4 0 0 1 75.56 28.98" />
              <path className="hub-logo-rim-glint" d="M33.96 33.35A37.4 37.4 0 0 1 50.22 25.42" />
            </g>
            <circle className="hub-logo-eye hub-logo-eye-dot" cx="76" cy="48" r="4.6" />
          </g>
        </g>
      </g>
    </svg>
  );
}

/** The shared vector bird without idle extras; every look without a mark draws it. */
export function DefaultBrandBird(props: BrandBirdArtProps) {
  return <VectorBrandBird {...props} />;
}

/** Pixel City's 16 px bird, drawn on the grid with crisp edges. */
export function PixelBrandBird({ size = 26, mode = "brand", typing = false }: BrandBirdArtProps) {
  const id = useId();
  const root = useRef<SVGSVGElement>(null);
  const jitter = [...id].reduce((n, ch) => (n * 31 + ch.charCodeAt(0)) >>> 0, 0) % 1_000 / 1_000;
  const motion = useLogoMotion(root, mode, typing, { jitter, stars: false, glint: false });
  return (
    <svg ref={root} data-scope="brand-bird" data-part="root" data-mode={mode}
      data-kind="pixel"
      data-typing={motion.state.typing && !motion.reduced ? "" : undefined}
      data-notifying={motion.state.notifying && !motion.reduced ? "" : undefined}
      data-reduced={motion.reduced ? "" : undefined} data-hidden={motion.hidden ? "" : undefined}
      className="hub-has-scope hub-scope-brand-bird hub-has-part hub-part-root"
      width={size} height={size} viewBox={PIXEL_VIEWBOX}
      shapeRendering="crispEdges"
      aria-hidden="true" focusable="false"
      onAnimationIteration={(event) => motion.iteration(event.animationName)}
    >
      <g className="hub-logo-bird">
        <path className="hub-logo-px-body" d="M5 2h5v1h-5zM4 3h1v1h-1zM7 3h4v1h-4zM3 4h1v1h-1zM5 4h7v1h-7zM2 5h1v1h-1zM4 5h5v1h-5zM10 5h2v1h-2zM2 6h10v1h-10zM2 7h10v1h-10zM2 8h10v1h-10zM2 9h9v1h-9zM2 10h8v1h-8zM2 11h6v1h-6zM1 12h5v1h-5zM1 13h3v1h-3zM0 14h2v1h-2zM0 15h1v1h-1z" />
        <path className="hub-logo-px-shade" d="M12 5h1v1h-1zM12 6h1v1h-1zM12 7h1v1h-1zM12 8h1v1h-1zM11 9h2v1h-2zM10 10h2v1h-2zM8 11h3v1h-3zM6 12h4v1h-4z" />
        <path className="hub-logo-px-hi" d="M5 3h2v1h-2zM4 4h1v1h-1zM3 5h1v1h-1z" />
        <g className="hub-logo-chirp-up">
          <path className="hub-logo-px-beak hub-logo-up" d="M12 4h1v1h-1zM13 5h3v1h-3zM13 6h2v1h-2z" />
        </g>
        <g className="hub-logo-chirp-low">
          <path className="hub-logo-px-beak hub-logo-low" d="M13 8h2v1h-2z" />
        </g>
        <rect className="hub-logo-px-lid hub-logo-eye" x="9" y="5" width="1" height="1" />
      </g>
    </svg>
  );
}
