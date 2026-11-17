import type { PackPalette } from "../../theme/themePack";

// Threshold's palette follows its semantic tokens, so a built-in preset or a
// user theme recolours the accents and initials with the rest of the look.
export const TERMINAL_PALETTE: PackPalette = {
  spaceAccents: ["var(--hub-text-primary)"],
  people: [{ a: "var(--hub-bg-window)", b: "var(--hub-bg-window)",
    ink: "var(--hub-text-primary)" }],
};
