import { DEFAULT_TERMINAL_COLORS } from "../../../../state/appearance/terminalColors";
import type { LookId } from "../../../theme/experiences";
import { hash, pixelPath, planetParams, planetPixels } from "./planets";

export function renderAvatar(seed: string, _initials: string, _look: LookId, px: number,
  colors = DEFAULT_TERMINAL_COLORS): string {
  const params = { ...planetParams(seed), radius: 11, squash: 1, tilt: 0,
    phase: .8, sun: hash(seed), dither: 0, kind: 0 };
  const path = pixelPath(planetPixels(params, true));
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}"
    viewBox="0 0 32 32" shape-rendering="crispEdges"><path fill="${colors.paper}"
    d="${path}"/></svg>`;
}
