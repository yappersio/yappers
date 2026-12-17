import { DeviceConnectionCue } from "./DeviceConnectionCue";
import { ChevronRight, Laptop } from "lucide-react";

import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { DeviceRemovalCue } from "./DeviceRemovalCue";
import { DeviceStateCue } from "./DeviceStateCue";
import {
  deviceDisplayName,
  deviceStateCounts,
  orderedDevices,
  type DeviceTarget,
} from "./deviceModel";
import { setHideRemovedDevices, useHideRemovedDevices } from "./deviceListPreferences";

/**
 * The device ledger (design-system 10.15, N): every device as a two-line row
 * (icon, name -- "This device" for the one in use --, then one caption line: how an active
 * device connects, or the state of any other, chevron). A
 * row's own anatomy matches `HubListRow`
 * (`data-scope="list-row"`, design-system 6.36) so it shares the shell's row
 * skin, but stays a real `<button>` -- one selection trigger per row, not a
 * navigation link -- so it needs no extra keyboard wiring.
 */
export function DeviceLedger({
  accountId = null,
  devices,
  selected,
  onSelect,
}: {
  accountId?: string | null;
  devices: readonly DeviceSnapshot[];
  selected: DeviceTarget | null;
  onSelect(target: DeviceTarget): void;
}) {
  const { messages } = useI18n();
  const account = accountId ?? "";
  const hideRemoved = useHideRemovedDevices(account);
  const ordered = orderedDevices(devices);
  const visible = hideRemoved ? ordered.filter((device) => device.status !== "revoked") : ordered;
  return (
    <section className="device-ledger" aria-labelledby="device-ledger-title">
      <div className="device-section-heading">
        <div>
          <h2 id="device-ledger-title" data-type="section-label">
            {messages.devices.ledgerTitle}
          </h2>
          <p className="hub-visually-hidden">{messages.devices.ledgerDescription}</p>
        </div>
        <span className="device-ledger-cap" data-type="meta" data-numeric="">
          {messages.devices.activeCount(deviceStateCounts(devices).active)}
        </span>
      </div>
      <HubCheckbox
        className="device-ledger-hide"
        size={16}
        checked={hideRemoved}
        onCheckedChange={(checked) => setHideRemovedDevices(account, checked)}
        label={messages.devices.hideRemoved}
      />
      <ol className="device-ledger-list">
        {visible.map((device) => {
          const name = deviceDisplayName(device, devices, messages.devices);
          const isSelected =
            selected !== null &&
            selected.deviceId === device.deviceId &&
            selected.deviceGeneration === device.deviceGeneration;
          return (
            <li key={`${device.deviceId}:${device.deviceGeneration}`}>
              <button
                type="button"
                data-scope="list-row"
                data-part="root"
                className="device-ledger-row hub-has-scope hub-scope-list-row hub-has-part hub-part-root"
                data-selected={isSelected ? "" : undefined}
                data-focus-origin="device-trigger"
                data-focus-target={`device:${device.deviceId}:${device.deviceGeneration}`}
                onClick={() =>
                  onSelect({ deviceId: device.deviceId, deviceGeneration: device.deviceGeneration })
                }
                aria-label={device.removal == null
                  ? messages.devices.openDetails(name)
                  : `${messages.devices.openDetails(name)} ${messages.devices.removal(device.removal)}`}
              >
                <span data-scope="list-row" data-part="icon" aria-hidden="true"
                  className="hub-has-scope hub-scope-list-row hub-has-part hub-part-icon"
                >
                  <Laptop size={16} />
                </span>
                <span data-scope="list-row" data-part="label" className="device-ledger-identity hub-has-scope hub-scope-list-row hub-has-part hub-part-label">
                  <strong data-type="nav-item" data-user-text="">{name}</strong>
                  {/* Signed in is the usual state, so an active row says only how it connects. */}
                  <span className="device-ledger-cues" data-type="caption">
                    {device.removal != null
                      ? <DeviceRemovalCue removal={device.removal} />
                      : device.status !== "active" && <DeviceStateCue status={device.status} />}
                    {device.removal == null && accountId !== null && device.status === "active" &&
                      <DeviceConnectionCue accountId={accountId} device={device} />}
                  </span>
                </span>
                <span data-scope="list-row" data-part="end" aria-hidden="true"
                  className="hub-has-scope hub-scope-list-row hub-has-part hub-part-end"
                >
                  <ChevronRight size={16} />
                </span>
              </button>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
