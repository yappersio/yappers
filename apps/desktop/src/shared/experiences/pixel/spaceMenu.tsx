import { Building2 } from "lucide-react";
import { lazy, Suspense } from "react";

import type { SpaceMenuKit } from "../../theme/themePack";
import { toast } from "../../ui/overlay/toast";
import { loadPixelBuildingPicker } from "./decor/loadBuildingPicker";

const LazyBuildingPicker = lazy(() => loadPixelBuildingPicker().then((module) => ({
  default: module.BuildingPicker,
})));

/** Pixel City's Space-menu entry: choose the building the Space's bar draws. */
export const pixelSpaceMenu: SpaceMenuKit = {
  items(context, messages) {
    return [{
      id: "building",
      label: messages.experiencePixel.building.choose,
      icon: <Building2 size={14} aria-hidden="true" />,
      onSelect() {
        void (async () => {
          try {
            await loadPixelBuildingPicker();
            context.openItem("building");
          } catch {
            toast.show({
              tone: "warning",
              title: messages.experiencePixel.building.loadFailed,
              dedupeKey: "pixel:building-picker-load",
            });
          }
        })();
      },
    }];
  },
  overlay(context) {
    if (context.activeItem !== "building") return null;
    return (
      <Suspense fallback={null}>
        <LazyBuildingPicker key={`${context.accountId}:${context.spaceId}`}
          accountId={context.accountId} spaceId={context.spaceId} spaceName={context.spaceName}
          onClose={context.closeItem} />
      </Suspense>
    );
  },
};
