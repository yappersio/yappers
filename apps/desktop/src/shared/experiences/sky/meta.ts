import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const skyMeta = {
  id: "sky",
  orbit: "sky",
  looks: [
    { id: "sky-light", scheme: "light", native: true },
    { id: "sky-dark", scheme: "dark", native: false },
  ],
  fonts: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
