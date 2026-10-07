import type {
  AppearanceConfig,
  AppearanceOverrides,
} from "../../../state/layout/appearanceSchema";

const MINIMUM_IMAGE_DIM = 0.55;

export function resolveAppearance(
  inherited: AppearanceConfig,
  overrides: AppearanceOverrides = {},
): AppearanceConfig {
  return applyReadabilityGuard({ ...inherited, ...overrides });
}

export function applyReadabilityGuard(
  appearance: AppearanceConfig,
): AppearanceConfig {
  if (appearance.background.kind === "managed-image") {
    return {
      ...appearance,
      background: {
        ...appearance.background,
        dim: Math.max(appearance.background.dim, MINIMUM_IMAGE_DIM),
      },
    };
  }
  return appearance;
}
