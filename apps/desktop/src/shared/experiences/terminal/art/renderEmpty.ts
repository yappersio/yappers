import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { DEFAULT_TERMINAL_COLORS } from "../../../../state/appearance/terminalColors";
import { EMPTY_ART_FAMILY, EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";

export function emptyPath(kind: EmptyArtKind): string {
  switch (EMPTY_ART_FAMILY[kind]) {
    case "people": return "M12.5 14.5h7v5h-7zM9.5 23v-3.5h13V23";
    case "place": return "M10 14.5h12v8H10zM15.5 15v7M11 18.5h10";
    case "devices": return "M9.5 13.5h13v8h-13zM7 23.5h18";
    case "trouble": return "M15.5 13v6M15 21.5h1";
    case "waiting": return "M12.5 13.5h7v2l-7 5v2h7v-2l-7-5z";
    case "nothing": return "M10 17.5h12M12 20.5h8";
    case "start": return "m8 15 3 3-3 3m6 .5h8";
  }
}

export const EMPTY_FRAME = "M3.5 6.5h25v19h-25zM3.5 10.5h25M6 8.5h2M10 8.5h2";

export function renderEmpty(kind: EmptyArtKind, _look: LookId,
  size: "inline" | "panel" | "page"): string {
  const px = EMPTY_ART_PX[size];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}"
    viewBox="0 0 32 32" shape-rendering="crispEdges" fill="none"
    stroke="${DEFAULT_TERMINAL_COLORS.paper}"><path d="${EMPTY_FRAME}${emptyPath(kind)}"/></svg>`;
}
