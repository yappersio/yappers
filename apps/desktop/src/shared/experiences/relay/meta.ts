import { BAHNSCHRIFT, type ThemePackMeta } from "../../theme/packMeta";

export const relayMeta = {
  id: "relay",
  orbit: "relay",
  looks: [{ id: "relay-dark", scheme: "dark", native: true }],
  fonts: [BAHNSCHRIFT, '400 16px "Fira Code"', '500 16px "Fira Code"'],
} as const satisfies ThemePackMeta;
