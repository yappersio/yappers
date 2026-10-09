import { lazy, Suspense } from "react";
import { useStore } from "zustand";
import type { SwitcherSpaceItem } from "../app/shell/switcherModel";
import { useSpaceIconUrl } from "../features/scopedSpaces/spaceImages";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";

// Look decor stays out of the startup graph: only the applied look's landmark is fetched.
const SpaceLandmark = lazy(() => import("../shared/experiences/pixel/decor/SpaceSwitcher")
  .then((module) => ({ default: module.SpaceLandmark })));
const DoorArt = lazy(() => import("../shared/experiences/relay/decor/SpaceSwitcher")
  .then((module) => ({ default: module.DoorArt })));

export function MobileSpaceArt({ item }: { item: SwitcherSpaceItem }) {
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  const image = useSpaceIconUrl(item.spaceId);
  if (experience === "pixel") return <span className="mobile-space-art mobile-space-art-pixel" aria-hidden="true">
    <Suspense fallback={null}><SpaceLandmark item={item} still /></Suspense>
    {image && <img className="mobile-space-icon-sign" src={image} alt="" draggable={false} />}
  </span>;
  if (experience === "relay") return <span className="mobile-space-art mobile-space-art-relay" aria-hidden="true">
    <Suspense fallback={null}><DoorArt item={item} still /></Suspense>
  </span>;
  return <HubAvatar image={image} seed={item.spaceId} name={item.name} size="large" standalone={false} />;
}
