import { DeviceConnectionCue } from "../devices/DeviceConnectionCue";
import { deviceConnectionView } from "../devices/deviceConnectionModel";
import { useDeviceConnections } from "../devices/deviceConnectionStore";
import { useCurrentSession } from "../../state/session/currentSession";
import { Laptop, Link2, MonitorSmartphone } from "lucide-react";
import { Link } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type { DeviceListSnapshot, DeviceSnapshot } from "../../bridge/backend";
import {
  deviceDisplayName,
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
 * panel links to Devices instead. "+N more" and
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
  const session = useCurrentSession(), reading = useDeviceConnections(accountId);
  const nameOf = (device: DeviceSnapshot) => deviceDisplayName(device, messages.devices);
  const { orbitDevices, hiddenCount } = deviceOrbitProjection(devices.items, MAX_HOME_DEVICE_NODES);
  const local = devices.items.find((device) => device.isLocal);
  // This device first, then the others the map shows.
  const rows = local === undefined ? orbitDevices : [local, ...orbitDevices];
  const alone = devices.items.length <= 1;
  const nowMs = Date.now();
  const connections = new Map(rows.map((device) => [deviceTargetKey(device),
    session !== null && session.accountId === accountId
      ? deviceConnectionView(device, session, reading.status === "ready" ? reading.snapshot : null, nowMs)
      : { state: "unknown" as const, lastSeenMs: null }]));
  const online = new Set(orbitDevices.filter((device) => connections.get(deviceTargetKey(device))?.state === "online")
    .map(deviceTargetKey));
  const map = alone ? null : deviceLinkMap(orbitDevices, messages.dock.localDevice, nameOf, online);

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
          data-part="all" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-all"
        >
          {text.allDevices}
        </Link>
      }
    >
      <div data-scope="home-devices" data-part="root" data-alone={alone ? "" : undefined} className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-root">
        {map !== null && (
          <div data-scope="home-devices" data-part="map" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-map">
            <LinkMap nodes={map.nodes} edges={map.edges} layout="centre" />
          </div>
        )}
        <div data-scope="home-devices" data-part="rows" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-rows">
          <ul data-scope="home-devices" data-part="list" aria-label={text.devicesTitle} className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-list">
            {rows.map((device) => (
              <li key={deviceTargetKey(device)} data-scope="home-devices" data-part="item" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-item">
                <button
                  type="button"
                  data-scope="home-devices"
                  data-part="device"
                  data-state={device.status}
                  data-focus-origin="device-trigger"
                  data-focus-target={`device:${deviceTargetKey(device)}`}
                  onClick={() => selectDevice(device)}
                  aria-label={messages.devices.openDetails(nameOf(device))} className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device"
                >
                  <span data-scope="home-devices" data-part="device-icon" aria-hidden="true" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device-icon">
                    <Laptop size={16} />
                  </span>
                  <span data-scope="home-devices" data-part="device-copy" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device-copy">
                    <span data-scope="home-devices" data-part="device-name" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device-name">
                      {nameOf(device)}
                    </span>
                    <span data-scope="home-devices" data-part="device-meta" data-type="caption" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device-meta">
                      {messages.devices.status(device.status)}
                      {/* A removed device has no connection to show, nor its separator. */}
                      {device.status !== "revoked" && <>
                        <span aria-hidden="true">{" · "}</span>
                        <DeviceConnectionCue accountId={accountId} device={device} />
                      </>}
                      <span aria-hidden="true">{" · "}</span>
                      <span data-scope="home-devices" data-part="device-id" data-numeric="" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-device-id">
                        {shortId(device.deviceId)}
                      </span>
                    </span>
                  </span>
                  <span
                    data-scope="home-devices"
                    data-part="state-dot"
                    data-connection={connections.get(deviceTargetKey(device))?.state ?? "unknown"}
                    aria-hidden="true" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-state-dot"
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
              data-part="show-more" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-show-more"
            >
              {text.moreDevices(hiddenCount)}
            </Link>
          )}
          {alone && (
            <div data-scope="home-devices" data-part="pair" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-pair">
              <Link
                to={productRoutePaths.devices}
                state={productLocationState(accountId)}
                data-scope="home-devices"
                data-part="pair-link" className="hub-has-scope hub-scope-home-devices hub-has-part hub-part-pair-link"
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
