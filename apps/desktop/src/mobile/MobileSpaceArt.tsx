import type { SwitcherSpaceItem } from "../app/shell/switcherModel";
import { useSpaceIconUrl } from "../features/scopedSpaces/spaceImages";
import { useMobileKit, useMobileSlot } from "../shared/theme/mobileKit";
import { useEffect } from "react";
import { useStore } from "zustand";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { placeKey } from "../shared/ui/art/placeModel";
import { queueWorldBakes } from "../shared/ui/portal/worldBakeQueue";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";

/** A Space's art in the dock and the voice summary: the look's dock item, else its avatar. */
export function MobileSpaceArt({ item, current = false, index }: { item: SwitcherSpaceItem; current?: boolean; index?: number }) {
  const KitItem = useMobileSlot("MobileDockItem");
  const kit = useMobileKit();
  const look = useStore(appliedAppearanceStore, state => state.effective.look);
  const key = placeKey(item.place);
  // The drawer's bounded set of places warms at idle, before a finger requests a trip. Every
  // switch reads an existing bitmap; no art generation or large blur belongs in its animation.
  useEffect(() => {
    if (kit.spaceSwitch === undefined) return;
    const timer = window.setTimeout(() => queueWorldBakes([item.place], undefined, "resident"), 1_000);
    return () => window.clearTimeout(timer);
  }, [kit.spaceSwitch, key, look]);
  const image = useSpaceIconUrl(item.spaceId);
  if (KitItem !== null) return <KitItem item={item} current={current} index={index} />;
  return <HubAvatar image={image} seed={item.spaceId} name={item.name} size="large" standalone={false} />;
}
