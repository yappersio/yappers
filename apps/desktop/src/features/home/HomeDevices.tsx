import { Laptop } from "lucide-react";
import { Link } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type { DeviceListSnapshot, DeviceSnapshot } from "../../bridge/backend";
import {
  deviceLinkMap,
  deviceOrbitProjection,
  deviceTargetKey,
} from "../devices/deviceModel";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { useDecor } from "../../shared/theme/decorSlots";
import { useUtilityStore } from "../../state/utility/utilityStore";

/** Devices shown before folding the rest into "+N more" (design-system 10.10). */
const MAX_HOME_DEVICE_NODES = 6;

/**
 * Home's "Your devices" (design-system 10.10): a static `LinkMap` of this
 * device and the account's other devices, paired with a real, accessible
 * list of the same devices (the map itself is decorative, design-system
 * 2.7). Clicking a device opens its inspector in the context column; "+N
 * more" opens Devices.
 */
export function HomeDevices({
  accountId,
  devices,
}: {
  accountId: string;
  devices: DeviceListSnapshot;
}) {
  const { messages } = useI18n();
  const openInspector = useUtilityStore((state) => state.openInspector);
  const LinkMap = useDecor("LinkMap");
  const nameOf = (device: DeviceSnapshot) =>
    device.isLocal
      ? messages.dock.localDevice
      : messages.dock.device(device.deviceGeneration, shortId(device.deviceId));
  const { orbitDevices, hiddenCount } = deviceOrbitProjection(devices.items, MAX_HOME_DEVICE_NODES);

  const map = deviceLinkMap(orbitDevices, messages.dock.localDevice, nameOf);

  function selectDevice(device: DeviceSnapshot) {
    void openInspector({
      kind: "device-detail",
      target: { deviceId: device.deviceId, deviceGeneration: device.deviceGeneration },
      origin: "device-trigger",
    });
  }

  return (
    <section data-scope="home-devices" data-part="root" aria-labelledby="home-devices-title">
      <h2
        id="home-devices-title"
        data-scope="home-devices"
        data-part="title"
        data-type="panel-title"
      >
        {messages.home.devicesTitle}
      </h2>
      <div data-scope="home-devices" data-part="map">
        <LinkMap nodes={map.nodes} edges={map.edges} layout="centre" />
      </div>
      <ul data-scope="home-devices" data-part="list" aria-label={messages.home.devicesTitle}>
        {orbitDevices.map((device) => (
          <li key={deviceTargetKey(device)} data-scope="home-devices" data-part="item">
            <button
              type="button"
              data-scope="home-devices"
              data-part="device"
              data-focus-origin="device-trigger"
              data-focus-target={`device:${deviceTargetKey(device)}`}
              onClick={() => selectDevice(device)}
              aria-label={messages.home.openDeviceDetails(nameOf(device), device.deviceGeneration)}
            >
              <Laptop aria-hidden="true" size={16} />
              <span data-scope="home-devices" data-part="device-name">
                {nameOf(device)}
              </span>
              <span
                data-scope="home-devices"
                data-part="state-dot"
                data-state={device.status}
                aria-hidden="true"
              />
              <span className="hub-visually-hidden">{messages.dock.deviceState(device.status)}</span>
            </button>
          </li>
        ))}
      </ul>
      {hiddenCount > 0 && (
        <Link
          to={productRoutePaths.devices}
          state={productLocationState(accountId)}
          data-scope="home-devices"
          data-part="show-more"
        >
          {messages.home.moreDevices(hiddenCount)}
        </Link>
      )}
    </section>
  );
}
