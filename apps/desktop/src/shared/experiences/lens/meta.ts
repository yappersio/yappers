import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const lensMeta = {
  id: "lens",
  orbit: "lens",
  looks: [
    { id: "lens-light", scheme: "light", native: true },
    { id: "lens-dark", scheme: "dark", native: false },
  ],
  fonts: [BAHNSCHRIFT, '400 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
