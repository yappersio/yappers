import { useStore } from "zustand";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { currentTheme, themeStateStore } from "../../shared/theme/themeState";
import { readableRoleColor, roleSurfacesForTheme } from "./roleColor";

export function useRoleSurfaces() {
  const look = useStore(appliedAppearanceStore, state => state.effective.look);
  const theme = useStore(themeStateStore, currentTheme);
  return { look, backgrounds: theme === null ? undefined : roleSurfacesForTheme(look, theme) };
}

export function useRoleColor(color: number | null): string | undefined {
  const { look, backgrounds } = useRoleSurfaces();
  return color === null ? undefined : readableRoleColor(color, look, backgrounds);
}
