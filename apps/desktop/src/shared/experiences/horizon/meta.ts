import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const horizonMeta = {
  id: "horizon",
  orbit: "horizon",
  looks: [{ id: "horizon-dark", scheme: "dark", native: true }],
  fonts: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
