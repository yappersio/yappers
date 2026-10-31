import { useStore } from "zustand";
import { getThemePack } from "../../shared/theme/packRegistry";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { readableRoleColor, roleSurfaces } from "./roleColor";

export function useRoleSurfaces() {
  const look = useStore(appliedAppearanceStore, state => state.effective.look);
  const terminalColors = useStore(appliedAppearanceStore, state =>
    getThemePack(state.effective.experience).roleSurfaces ? state.effective.terminalColors : null);
  return { look, backgrounds: terminalColors ? roleSurfaces(look, terminalColors) : undefined };
}

export function useRoleColor(color: number | null): string | undefined {
  const { look, backgrounds } = useRoleSurfaces();
  return color === null ? undefined : readableRoleColor(color, look, backgrounds);
}
