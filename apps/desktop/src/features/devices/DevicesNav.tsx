import { NavSlot } from "../../app/shell/RegionSlots";
import { useI18n } from "../../i18n/I18nProvider";
import type { DeviceSnapshot } from "../../bridge/backend";
import { DeviceLedger } from "./DeviceLedger";
import type { DeviceTarget } from "./deviceModel";

/** The Devices route's nav column: the device ledger alone (design-system 10.15, N). */
export function DevicesNav({
  devices,
  selected,
  onSelect,
}: {
  devices: readonly DeviceSnapshot[];
  selected: DeviceTarget | null;
  onSelect(target: DeviceTarget): void;
}) {
  const { messages } = useI18n();
  return (
    <NavSlot label={messages.devices.title}>
      <DeviceLedger devices={devices} selected={selected} onSelect={onSelect} />
    </NavSlot>
  );
}
