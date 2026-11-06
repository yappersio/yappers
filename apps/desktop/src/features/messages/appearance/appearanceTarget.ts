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
  if (target.scope === "canvas") {
    return document.messages.canvas.appearance;
  }
  return null;
}

export function resolveAppearanceTarget(
  document: UiLayoutDocument,
  target: MessagesAppearanceTarget,
): AppearanceConfig | null {
  const layer = readAppearanceLayer(document, target);
  if (layer === null) return null;
  return resolveAppearance(layer as AppearanceConfig);
}
