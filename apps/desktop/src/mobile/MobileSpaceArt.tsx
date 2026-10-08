import { useStore } from "zustand";
import type { SwitcherSpaceItem } from "../app/shell/switcherModel";
import { useSpaceIconUrl } from "../features/scopedSpaces/spaceImages";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { SpaceLandmark } from "../shared/experiences/pixel/decor/SpaceSwitcher";
import { DoorArt } from "../shared/experiences/relay/decor/SpaceSwitcher";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";

export function MobileSpaceArt({ item }: { item: SwitcherSpaceItem }) {
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  const image = useSpaceIconUrl(item.spaceId);
  if (experience === "pixel") return <span className="mobile-space-art mobile-space-art-pixel" aria-hidden="true">
    <SpaceLandmark item={item} still />
    {image && <img className="mobile-space-icon-sign" src={image} alt="" draggable={false} />}
  </span>;
  if (experience === "relay") return <span className="mobile-space-art mobile-space-art-relay" aria-hidden="true"><DoorArt item={item} still /></span>;
  return <HubAvatar image={image} seed={item.spaceId} name={item.name} size="large" standalone={false} />;
}
