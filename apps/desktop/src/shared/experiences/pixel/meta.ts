import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const pixelMeta = {
  id: "pixel",
  orbit: "pixel",
  looks: [
    { id: "pixel-light", scheme: "light", native: true },
    { id: "pixel-dark", scheme: "dark", native: false },
  ],
  fonts: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
