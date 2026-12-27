import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { lastSeenText } from "../../shared/presence/personPresence";
import { deviceConnectionLastSeenMs, type DeviceConnectionView } from "./deviceConnectionModel";
import { useDeviceConnectionView } from "./deviceConnectionStore";

/** Whether a device is reachable, and when it was last seen; a removed device has no connection to show. */
export function DeviceConnectionCue({ accountId, device, connection }: {
  accountId: string;
  device: DeviceSnapshot;
  /** The inspector's shared reading; omitted, the cue subscribes on its own. */
  connection?: DeviceConnectionView;
}) {
  if (device.status === "revoked") return null;
  return connection === undefined
    ? <LiveDeviceConnectionCue accountId={accountId} device={device} />
    : <DeviceConnectionText device={device} connection={connection} />;
}

function LiveDeviceConnectionCue({ accountId, device }: { accountId: string; device: DeviceSnapshot }) {
  return <DeviceConnectionText device={device} connection={useDeviceConnectionView(accountId, device)} />;
}

function DeviceConnectionText({ device, connection }: {
  device: DeviceSnapshot;
  connection: DeviceConnectionView;
}) {
  const { messages, localeTag } = useI18n();
  const now = Date.now();
  const text = messages.devices;
  const seen = connection.state === "online" || connection.state === "checking" ? null
    : lastSeenText(now, deviceConnectionLastSeenMs(device, connection), localeTag, messages.spaceAdmin);
  const label = connection.state === "online" ? text.connectionOnline
    : connection.state === "checking" ? text.connectionChecking
    : connection.state === "offline" ? text.connectionOffline : text.connectionUnknown;
  return <span className="device-connection-cue" data-device-connection={connection.state}>{seen === null ? label : `${label} · ${seen}`}</span>;
}
