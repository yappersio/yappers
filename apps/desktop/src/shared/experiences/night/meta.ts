import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const nightMeta = {
  id: "night",
  orbit: "night",
  looks: [{ id: "night-dark", scheme: "dark", native: true }],
  fonts: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
