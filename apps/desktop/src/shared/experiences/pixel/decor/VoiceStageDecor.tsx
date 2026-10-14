// Pixel City's voice rooftop (design-system 4.5 "Voice rooftop"; the
// mockup's `.vstage`): sky bands with dither rows between them, big pixel
// clouds drifting in steps, a festoon of lights sagging across the top whose
// bulbs twinkle in steps, and the rooftop at the bottom -- two city layers
// with lit windows, the railing, the tiles and four potted plants -- drawn
// as one pixel grid of 4 px cells snapped to device pixels. The tiles stand
// on it (the voice screen's). Decoration only; its loops are ambient.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { lcg, PixelGrid } from "../art/pixelArt";
import { CLOUD_ROWS, type CloudKind } from "../art/sprites";
import { isPixelLook, type PixelLook } from "../palettes";
import { BULB_KEYS, BULB_MS } from "../portal/curves";
import { PixelCanvas, PixelSprite, snappedCell } from "./PixelSprite";
import { CLOUD_LEAVE_AT, CLOUD_STEPS, cloudPose } from "./skyline";

/** The rooftop's cells (4 CSS px each) and its rows (the mockup's 288 x 64 `voiceBackdrop`). */
const ROOF_CELL = 4;
const ROOF_ROWS = 64;

const ROOF: Readonly<
  Record<PixelLook, { far: string; farLit: string; near: string; floor: string; rail: string; tile: string; edge: string; joint: string }>
> = {
  "pixel-light": { far: "#b3d2ee", farLit: "#d4e6f6", near: "#9cc3e6", floor: "#e8d9b8", rail: "#0d2130", tile: "#f6ebcf", edge: "#cdb382", joint: "#d9c69e" },
  "pixel-dark": { far: "#1b3a5c", farLit: "#ffd66e", near: "#142c47", floor: "#2b4a6b", rail: "#040c14", tile: "#35587a", edge: "#1c3452", joint: "#24425f" },
};

const PLANT = ["..gGGg..", ".gGGGGg.", "gGGgGGGg", ".gGGGGg.", "..gGGg..", "...tt...", ".PPPPPP.", ".pPPPPp.", "..pppp.."];
const PLANT_PALETTE = { g: "#2c7443", G: "#3f9a5a", t: "#6b4a33", P: "#c85a3c", p: "#9c4029" };
/** The plants' columns from each end (the mockup's 14, 26 and 252, 266 of 288). */
const PLANTS_START = [14, 26] as const;
const PLANTS_END = [36, 22] as const;

/** The rooftop for a stage `cols` cells wide (the mockup's `voiceBackdrop`, seed 21). */
export function rooftop(cols: number, look: PixelLook): PixelGrid {
  const grid = new PixelGrid(cols, ROOF_ROWS);
  const colours = ROOF[look];
  const random = lcg(21);
  let x = 0;
  while (x < cols) {
    const w = 3 + Math.floor(random() * 7);
    const h = 6 + Math.floor(random() * 22);
    grid.rect(x, ROOF_ROWS - h - 14, w, h + 14, colours.far);
    for (let y = ROOF_ROWS - h - 12; y < 50; y += 3) {
      for (let column = x + 1; column < x + w - 1; column += 2) if (random() < 0.3) grid.set(column, y, colours.farLit);
    }
    x += w + (random() < 0.3 ? 1 : 0);
  }
  x = 0;
  while (x < cols) {
    const w = 4 + Math.floor(random() * 8);
    const h = 4 + Math.floor(random() * 12);
    grid.rect(x, ROOF_ROWS - h - 8, w, h + 8, colours.near);
    x += w;
  }
  grid.band(52, ROOF_ROWS, colours.floor);
  grid.band(52, 53, colours.rail);
  grid.band(53, 55, colours.tile);
  grid.band(55, 56, colours.edge);
  for (let column = 0; column < cols; column += 12) grid.rect(column, 56, 1, 8, colours.joint);
  const plant = { rows: PLANT, palette: PLANT_PALETTE };
  for (const column of PLANTS_START) grid.sprite(plant, column, 43);
  for (const fromEnd of PLANTS_END) grid.sprite(plant, cols - fromEnd, 43);
  return grid;
}

/** The festoon (the mockup's `lightsSVG`, 576 x 45 cells of 2 px): the string's y at cell `x`. */
const FESTOON_CELLS = 576;
function festoonY(x: number): number {
  return Math.round(6 + 12 * Math.sin((x / FESTOON_CELLS) * Math.PI) ** 1.2);
}
const BULB_COLOURS = ["#ffd66e", "#ff8a6b", "#8fe0ef", "#fff5d8"] as const;
const BULBS = Array.from({ length: FESTOON_CELLS / 24 }, (_, index) => {
  const x = index * 24 + 12;
  return { x, y: festoonY(x), colour: BULB_COLOURS[index % 4], delay: -((x * 37) % BULB_MS) };
});
const FESTOON_PATH = Array.from({ length: FESTOON_CELLS }, (_, x) => `M${x} ${festoonY(x)}h1v1h-1z`).join("");

function Festoon() {
  const bulbs = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", bulbs, (element) =>
    [...element.children].map((bulb, index) =>
      bulb.animate(BULB_KEYS, { duration: BULB_MS, delay: BULBS[index]?.delay ?? 0, iterations: Infinity }),
    ),
  );
  return (
    <span data-scope="voice-stage-decor" data-part="festoon"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-festoon"
    >
      <svg data-scope="voice-stage-decor" data-part="string" viewBox={`0 0 ${FESTOON_CELLS} 45`} shapeRendering="crispEdges" aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-string"
      >
        <path d={FESTOON_PATH} />
      </svg>
      <span ref={bulbs} data-scope="voice-stage-decor" data-part="bulbs"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-bulbs"
      >
        {BULBS.map((bulb) => (
          <i
            key={bulb.x}
            data-scope="voice-stage-decor"
            data-part="bulb"
            style={{ "--_x": bulb.x - 1, "--_y": bulb.y + 1, background: bulb.colour } as CSSProperties}
            className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-bulb"
          />
        ))}
      </span>
    </span>
  );
}

/** The stage's clouds (the mockup's `vclouds`: scale 4, 240 s, delays `d - i * 23` s). */
const STAGE_CLOUDS: ReadonlyArray<{ kind: CloudKind; y: number; delay: number }> = (
  [
    ["c", 20, 0],
    ["a", 90, -60],
    ["b", 160, -130],
    ["a", 40, -170],
  ] as const
).map(([kind, y, delay], index) => ({ kind, y, delay: delay - index * 23 }));
const STAGE_CLOUD_MS = 240_000;
const STAGE_CLOUD_ENTER = 1460;
const STAGE_CLOUD_PALETTE = {
  "pixel-light": { H: "#ffffff", C: "#f7f9fc", S: "#d6e6f4" },
  "pixel-dark": { H: "#3d5a7a", C: "#2b4a6b", S: "#1c3452" },
} as const;

function StageClouds({ look }: { look: PixelLook }) {
  const clouds = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", clouds, (element) =>
    [...element.children].map((cloud, index) =>
      cloud.animate([{ transform: `translateX(${STAGE_CLOUD_ENTER}px)` }, { transform: `translateX(${CLOUD_LEAVE_AT}px)` }], {
        duration: STAGE_CLOUD_MS,
        delay: (STAGE_CLOUDS[index]?.delay ?? 0) * 1000,
        iterations: Infinity,
        easing: `steps(${CLOUD_STEPS}, jump-none)`,
      }),
    ),
  );
  return (
    <span ref={clouds} data-scope="voice-stage-decor" data-part="clouds"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-clouds"
    >
      {STAGE_CLOUDS.map((cloud, index) => (
        <span
          key={index}
          data-scope="voice-stage-decor"
          data-part="cloud"
          style={
            {
              "--_y": `${cloud.y}px`,
              transform: `translateX(${cloudPose(STAGE_CLOUD_ENTER, CLOUD_LEAVE_AT, STAGE_CLOUD_MS / 1000, cloud.delay)}px)`,
            } as CSSProperties
          }
          className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-cloud"
        >
          <PixelSprite sprite={{ rows: CLOUD_ROWS[cloud.kind], palette: STAGE_CLOUD_PALETTE[look] }} unit={2} />
        </span>
      ))}
    </span>
  );
}

const NO_WINDOW = { width: 1440, height: 900 };

/**
 * The stage's width in rooftop cells: measured by a ResizeObserver (never in
 * a commit) and taken at first, then again only once a window resize settles
 * (the rooftop is never redrawn per resize tick).
 */
function useColumns(root: RefObject<HTMLElement | null>, cell: number): number {
  const settled = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  const measured = useRef(0);
  const [cols, setCols] = useState(0);
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    const observer = new ResizeObserver((entries) => {
      measured.current = entries[0]?.contentRect.width ?? 0;
      setCols((current) => (current === 0 ? Math.ceil(measured.current / cell) : current));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [root, cell]);
  useEffect(() => {
    if (measured.current > 0) setCols(Math.ceil(measured.current / cell));
  }, [settled, cell]);
  return cols;
}

export function VoiceStageDecor(_props: DecorSlotProps["VoiceStageDecor"]) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const root = useRef<HTMLDivElement>(null);
  const pixelLook = isPixelLook(look) ? look : "pixel-light";
  const cell = snappedCell(ROOF_CELL, dpr);
  const cols = useColumns(root, cell);
  const roof = useMemo(() => (cols > 0 ? rooftop(cols, pixelLook) : null), [cols, pixelLook]);
  return (
    <div ref={root} data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
    >
      <i data-scope="voice-stage-decor" data-part="dither" data-band="1"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-dither"
      />
      <i data-scope="voice-stage-decor" data-part="dither" data-band="2"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-dither"
      />
      <i data-scope="voice-stage-decor" data-part="dither" data-band="3"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-dither"
      />
      <i data-scope="voice-stage-decor" data-part="dither" data-band="4"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-dither"
      />
      <StageClouds look={pixelLook} />
      {roof !== null && <PixelCanvas grid={roof} cell={cell} scope="voice-stage-decor" part="rooftop" />}
      <Festoon />
    </div>
  );
}
