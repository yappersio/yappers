import type {
  AppearanceConfig,
  AppearanceOverrides,
} from "../../../state/layout/appearanceSchema";

const MINIMUM_IMAGE_DIM = 0.25;
const MINIMUM_SURFACE_OPACITY = 0.72;
const MINIMUM_ACCENT_SURFACE_OPACITY = 0.82;

export function resolveAppearance(
  inherited: AppearanceConfig,
  overrides: AppearanceOverrides = {},
): AppearanceConfig {
  return applyReadabilityGuard({ ...inherited, ...overrides });
}

export function applyReadabilityGuard(
  appearance: AppearanceConfig,
): AppearanceConfig {
  const guarded = {
    ...appearance,
    surfaceOpacity: Math.max(
      appearance.surfaceOpacity,
      MINIMUM_SURFACE_OPACITY,
    ),
  };
  if (appearance.background.kind === "managed-image") {
    return {
      ...guarded,
      background: {
        ...appearance.background,
        dim: Math.max(appearance.background.dim, MINIMUM_IMAGE_DIM),
      },
    };
  }
  if (
    appearance.background.kind === "safe-color" &&
    appearance.background.token === "accent"
  ) {
    return {
      ...guarded,
      surfaceOpacity: Math.max(
        appearance.surfaceOpacity,
        MINIMUM_ACCENT_SURFACE_OPACITY,
      ),
    };
  }
  return guarded;
}
