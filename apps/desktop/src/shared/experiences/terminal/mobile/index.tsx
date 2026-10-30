import type { MobileKit, MobileSlotProps } from "../../../theme/mobileKit";
import { SpaceMark } from "../decor/SpaceMark";
import "./mobile.css";

function DockItem({ item }: MobileSlotProps["MobileDockItem"]) {
  return <SpaceMark spaceId={item.spaceId} />;
}

export const terminalMobileKit: MobileKit = {
  slots: { MobileDockItem: DockItem },
  fonts: { "--hub-font-ui": '\"Inter\",system-ui,sans-serif' },
};
