import { useStore } from "zustand";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { readableRoleColor, roleSurfaces } from "./roleColor";

export function useRoleSurfaces() {
  const { look, terminalColors } = useStore(appliedAppearanceStore, state => state.effective);
  return { look, backgrounds: roleSurfaces(look, terminalColors) };
}

export function useRoleColor(color: number | null): string | undefined {
  const { look, backgrounds } = useRoleSurfaces();
  return color === null ? undefined : readableRoleColor(color, look, backgrounds);
}
