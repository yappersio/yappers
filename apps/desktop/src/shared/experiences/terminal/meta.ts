import type { ThemePackMeta } from "../../theme/packMeta";

export const terminalMeta = {
  id: "terminal",
  orbit: "terminal",
  looks: [{ id: "terminal-dark", scheme: "dark", native: true }],
  fonts: ['400 24px "Threshold Grid"'],
} as const satisfies ThemePackMeta;
