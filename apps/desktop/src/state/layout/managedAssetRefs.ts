import type {
  AppearanceConfig,
  AppearanceOverrides,
} from "./appearanceSchema";
import type { UiLayoutDocument } from "./schema";

type AppearanceLayer = AppearanceConfig | AppearanceOverrides;

export function collectManagedBackgroundAssetIds(
  document: UiLayoutDocument,
): Set<string> {
  const assetIds = new Set<string>();
  addManagedBackgroundAssetId(document.messages.defaults.appearance, assetIds);
  for (const appearance of Object.values(document.messages.canvas.chats)) {
    addManagedBackgroundAssetId(appearance, assetIds);
  }
  return assetIds;
}

export function collectAppearanceManagedBackgroundAssetIds(
  appearance: AppearanceLayer,
): Set<string> {
  const assetIds = new Set<string>();
  addManagedBackgroundAssetId(appearance, assetIds);
  return assetIds;
}

function addManagedBackgroundAssetId(
  appearance: AppearanceLayer,
  assetIds: Set<string>,
) {
  if (appearance.background?.kind === "managed-image") {
    assetIds.add(appearance.background.assetId);
  }
}
