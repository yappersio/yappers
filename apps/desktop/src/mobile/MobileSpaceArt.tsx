import type { SwitcherSpaceItem } from "../app/shell/switcherModel";
import { useSpaceIconUrl } from "../features/scopedSpaces/spaceImages";
import { useMobileSlot } from "../shared/theme/mobileKit";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";

/** A Space's art in the dock and the voice summary: the look's dock item, else its avatar. */
export function MobileSpaceArt({ item, current = false }: { item: SwitcherSpaceItem; current?: boolean }) {
  const KitItem = useMobileSlot("MobileDockItem");
  const image = useSpaceIconUrl(item.spaceId);
  if (KitItem !== null) return <KitItem item={item} current={current} />;
  return <HubAvatar image={image} seed={item.spaceId} name={item.name} size="large" standalone={false} />;
}
