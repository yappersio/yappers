import { Laptop, Link2, MonitorSmartphone } from "lucide-react";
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
import { HomePanel } from "./HomePanel";

/** Devices shown before folding the rest into "+N more" (design-system 10.10). */
const MAX_HOME_DEVICE_NODES = 6;

/**
 * Home's "Your devices" (design-system 10.10, THEME2): a panel listing this
 * device and the account's other devices as rows (name, state, short id);
 * each opens its inspector in the context column. With other devices the
 * look's static `LinkMap` sits beside the rows (decorative; the rows are the
 * accessible list); with this device alone there is nothing to map, so the
 * panel says how to add one and links to Devices instead. "+N more" and
 * "All devices" open Devices.
 */
export function HomeDevices({
  accountId,
  devices,
}: {
  accountId: string;
  devices: DeviceListSnapshot;
}) {
  const { messages } = useI18n();
  const text = messages.home;
  const openInspector = useUtilityStore((state) => state.openInspector);
  const LinkMap = useDecor("LinkMap");
  const nameOf = (device: DeviceSnapshot) =>
    device.isLocal
      ? messages.dock.localDevice
      : messages.dock.device(device.deviceGeneration, shortId(device.deviceId));
  const { orbitDevices, hiddenCount } = deviceOrbitProjection(devices.items, MAX_HOME_DEVICE_NODES);
  const local = devices.items.find((device) => device.isLocal);
  // This device first, then the others the map shows.
  const rows = local === undefined ? orbitDevices : [local, ...orbitDevices];
  const alone = devices.items.length <= 1;
  const map = alone ? null : deviceLinkMap(orbitDevices, messages.dock.localDevice, nameOf);

  function selectDevice(device: DeviceSnapshot) {
    void openInspector({
      kind: "device-detail",
      target: { deviceId: device.deviceId, deviceGeneration: device.deviceGeneration },
      origin: "device-trigger",
    });
  }

  return (
    <HomePanel
      id="home-devices-title"
      panel="devices"
      icon={<MonitorSmartphone size={16} />}
      title={text.devicesTitle}
      meta={
        <Link
          to={productRoutePaths.devices}
          state={productLocationState(accountId)}
          data-scope="home-devices"
          data-part="all"
        >
          {text.allDevices}
        </Link>
      }
    >
      <div data-scope="home-devices" data-part="root" data-alone={alone ? "" : undefined}>
        {map !== null && (
          <div data-scope="home-devices" data-part="map">
            <LinkMap nodes={map.nodes} edges={map.edges} layout="centre" />
          </div>
        )}
        <div data-scope="home-devices" data-part="rows">
          <ul data-scope="home-devices" data-part="list" aria-label={text.devicesTitle}>
            {rows.map((device) => (
              <li key={deviceTargetKey(device)} data-scope="home-devices" data-part="item">
                <button
                  type="button"
                  data-scope="home-devices"
                  data-part="device"
                  data-state={device.status}
                  data-focus-origin="device-trigger"
                  data-focus-target={`device:${deviceTargetKey(device)}`}
                  onClick={() => selectDevice(device)}
                  aria-label={text.openDeviceDetails(nameOf(device), device.deviceGeneration)}
                >
                  <span data-scope="home-devices" data-part="device-icon" aria-hidden="true">
                    <Laptop size={16} />
                  </span>
                  <span data-scope="home-devices" data-part="device-copy">
                    <span data-scope="home-devices" data-part="device-name">
                      {nameOf(device)}
                    </span>
                    <span data-scope="home-devices" data-part="device-meta" data-type="caption">
                      {messages.dock.deviceState(device.status)}
                      <span aria-hidden="true">{" · "}</span>
                      <span data-scope="home-devices" data-part="device-id" data-numeric="">
                        {shortId(device.deviceId)}
                      </span>
                    </span>
                  </span>
                  <span
                    data-scope="home-devices"
                    data-part="state-dot"
                    data-state={device.status}
                    aria-hidden="true"
                  />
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
              {text.moreDevices(hiddenCount)}
            </Link>
          )}
          {alone && (
            <div data-scope="home-devices" data-part="pair">
              <p data-scope="home-devices" data-part="pair-hint" data-type="caption">
                {text.pairDeviceHint}
              </p>
              <Link
                to={productRoutePaths.devices}
                state={productLocationState(accountId)}
                data-scope="home-devices"
                data-part="pair-link"
              >
                <Link2 aria-hidden="true" size={14} />
                <span>{messages.devices.pairDevice}</span>
              </Link>
            </div>
          )}
        </div>
      </div>
    </HomePanel>
  );
}
