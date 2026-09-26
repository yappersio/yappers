import type {
  AppearanceConfig,
  AppearanceOverrides,
  MessagesAppearanceTarget,
} from "../../../state/layout/appearanceSchema";
import type { UiLayoutDocument } from "../../../state/layout/schema";
import { resolveAppearance } from "./appearanceResolver";

export function readAppearanceLayer(
  document: UiLayoutDocument,
  target: MessagesAppearanceTarget,
): AppearanceConfig | AppearanceOverrides | null {
  if (target.accountId !== document.accountId) return null;
  if (target.scope === "defaults") {
    return document.messages.defaults.appearance;
  }
  if (target.scope === "classic") {
    return document.messages.classic.appearance;
  }
  const canvas = document.messages.canvases[target.canvasId];
  if (canvas === undefined) return null;
  if (target.scope === "canvas") return canvas.appearance;
  return canvas.panels[target.panelId]?.appearanceOverrides ?? null;
}

export function resolveAppearanceTarget(
  document: UiLayoutDocument,
  target: MessagesAppearanceTarget,
): AppearanceConfig | null {
  const layer = readAppearanceLayer(document, target);
  if (layer === null) return null;
  if (target.scope === "panel") {
    const canvas = document.messages.canvases[target.canvasId];
    return resolveAppearance(canvas.appearance, layer);
  }
  return resolveAppearance(layer as AppearanceConfig);
}

export function appearanceOverridesBetween(
  inherited: AppearanceConfig,
  effective: AppearanceConfig,
): AppearanceOverrides {
  const overrides: AppearanceOverrides = {};
  for (const key of Object.keys(effective) as (keyof AppearanceConfig)[]) {
    if (!sameValue(inherited[key], effective[key])) {
      Object.assign(overrides, { [key]: structuredClone(effective[key]) });
    }
  }
  return overrides;
}

function sameValue(left: unknown, right: unknown): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}
