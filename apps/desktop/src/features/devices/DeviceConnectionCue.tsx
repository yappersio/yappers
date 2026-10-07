import type { DeviceSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { lastSeenText } from "../../shared/presence/personPresence";
import { useCurrentSession } from "../../state/session/currentSession";
import { deviceConnectionView } from "./deviceConnectionModel";
import { useDeviceConnections } from "./deviceConnectionStore";

/** Whether a device is reachable, and when it was last seen; a removed device has no connection to show. */
export function DeviceConnectionCue({ accountId, device }: { accountId: string; device: DeviceSnapshot }) {
  return device.status === "revoked" ? null : <LiveDeviceConnectionCue accountId={accountId} device={device} />;
}

function LiveDeviceConnectionCue({ accountId, device }: { accountId: string; device: DeviceSnapshot }) {
  const { messages, localeTag } = useI18n();
  const session = useCurrentSession(), reading = useDeviceConnections(accountId);
  const now = Date.now();
  const connection = session === null || session.accountId !== accountId ? { state: "unknown" as const, lastSeenMs: null }
    : deviceConnectionView(device, session, reading.status === "ready" ? reading.snapshot : null, now);
  const text = messages.devices;
  const seen = connection.state === "online" ? null : lastSeenText(now, connection.lastSeenMs, localeTag, messages.spaceAdmin);
  const label = connection.state === "online" ? text.connectionOnline : connection.state === "offline" ? text.connectionOffline : text.connectionUnknown;
  return <span className="device-connection-cue" data-device-connection={connection.state}>{seen === null ? label : `${label} · ${seen}`}</span>;
}
