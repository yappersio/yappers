import { useLayoutEffect, useRef, useState } from "react";

import { cutCornerRingPath, type CutSide } from "./cutCornerPath";

interface RingGeometry {
  width: number;
  height: number;
  tl: number;
  tr: number;
  br: number;
  bl: number;
  line: number;
  focus: number;
}

const SIDES = new Set<CutSide>(["top", "right", "bottom", "left"]);

/**
 * Relay's one-stroke cut frame. It reads the caller's per-corner variables
 * from its host (the Canvas window), so every surface keeps configuring its
 * own cuts, line colour and width. The focus line is a second path over the
 * grey frame; it never recolours it.
 */
export function RelayCutRing({ hiddenSides = "" }: { hiddenSides?: string }) {
  const ref = useRef<SVGSVGElement | null>(null);
  const [geometry, setGeometry] = useState<RingGeometry | null>(null);

  useLayoutEffect(() => {
    const svg = ref.current;
    const host = svg?.parentElement;
    if (host === null || host === undefined) return undefined;
    let frame = 0;
    const measure = (box?: { width: number; height: number }) => {
      const style = getComputedStyle(host);
      const rect = box ?? {
        width: host.getBoundingClientRect().width,
        height: host.getBoundingClientRect().height,
      };
      const next: RingGeometry = {
        width: rect.width,
        height: rect.height,
        tl: pixels(style, "--hub-cut-tl"),
        tr: pixels(style, "--hub-cut-tr"),
        br: pixels(style, "--hub-cut-br"),
        bl: pixels(style, "--hub-cut-bl"),
        line: pixels(style, "--_line-w", "--hub-line-width", 1),
        focus: pixels(style, "--hub-focus-width", undefined, 2),
      };
      setGeometry(current => (current !== null && sameGeometry(current, next) ? current : next));
    };
    const schedule = (box?: { width: number; height: number }) => {
      if (frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        measure(box);
      });
    };
    const observer = new ResizeObserver(([entry]) => {
      const size = entry?.borderBoxSize?.[0];
      schedule(size === undefined ? undefined : { width: size.inlineSize, height: size.blockSize });
    });
    observer.observe(host);
    const themes = new MutationObserver(() => schedule());
    themes.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
    measure();
    return () => {
      observer.disconnect();
      themes.disconnect();
      if (frame !== 0) cancelAnimationFrame(frame);
    };
  }, []);

  const hidden = hiddenSides.split(" ").filter((side): side is CutSide => SIDES.has(side as CutSide));
  return (
    <svg
      ref={ref}
      data-scope="relay-cut-ring"
      data-part="root"
      xmlns="http://www.w3.org/2000/svg"
      viewBox={geometry === null ? undefined : `0 0 ${geometry.width} ${geometry.height}`}
      preserveAspectRatio="none"
      aria-hidden="true"
      focusable="false"
      className="hub-has-scope hub-scope-relay-cut-ring hub-has-part hub-part-root"
    >
      {geometry !== null && (
        <>
          <path
            data-scope="relay-cut-ring"
            data-part="frame"
            data-ring="base"
            d={cutCornerRingPath(geometry.width, geometry.height, geometry, geometry.line, hidden)}
            fill="none"
            stroke="none"
            vectorEffect="non-scaling-stroke"
            className="hub-has-scope hub-scope-relay-cut-ring hub-has-part hub-part-frame"
          />
          <path
            data-scope="relay-cut-ring"
            data-part="focus"
            data-ring="focus"
            d={cutCornerRingPath(geometry.width, geometry.height, geometry, geometry.focus, hidden)}
            fill="none"
            stroke="none"
            vectorEffect="non-scaling-stroke"
            className="hub-has-scope hub-scope-relay-cut-ring hub-has-part hub-part-focus"
          />
        </>
      )}
    </svg>
  );
}

function pixels(
  style: CSSStyleDeclaration,
  name: string,
  fallbackName?: string,
  fallback = 0,
): number {
  const own = Number.parseFloat(style.getPropertyValue(name));
  if (Number.isFinite(own) && own >= 0) return own;
  if (fallbackName !== undefined) {
    const inherited = Number.parseFloat(style.getPropertyValue(fallbackName));
    if (Number.isFinite(inherited) && inherited >= 0) return inherited;
  }
  return fallback;
}

function sameGeometry(left: RingGeometry, right: RingGeometry): boolean {
  return left.width === right.width && left.height === right.height
    && left.tl === right.tl && left.tr === right.tr
    && left.br === right.br && left.bl === right.bl
    && left.line === right.line && left.focus === right.focus;
}
