import { useMemo } from "react";
import { useStore } from "zustand";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { terminalPaints } from "../../state/appearance/terminalColors";
import { readableRoleColor } from "./roleColor";

/** Preserve role hue while making names readable on the active surfaces. */
export function useRoleColor(color: number | null): string | undefined {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const pair = useStore(appliedAppearanceStore, state =>
    state.effective.look === "terminal-dark" ? state.effective.terminalColors : null);
  const backgrounds = useMemo(() => {
    if (!pair) return undefined;
    const { ink, line } = terminalPaints(pair);
    return [ink, line];
  }, [pair]);
  return color === null ? undefined : readableRoleColor(color, look, backgrounds);
}
