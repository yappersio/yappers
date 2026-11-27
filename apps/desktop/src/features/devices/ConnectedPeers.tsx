import { useEffect, useMemo, useSyncExternalStore } from "react";
import { Network, RefreshCw } from "lucide-react";
import { getConnectedPeers, type ConnectedPeerBinding } from "../../bridge/connectedPeersBridge";
import type { DeviceSnapshot } from "../../bridge/backend";
import { deviceDisplayName } from "./deviceModel";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HomePanel } from "../home/HomePanel";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import { connectedBindingKey, connectedPeerNames, connectedPeerPath } from "./connectedPeersModel";
import { createConnectedPeersQuery, type ConnectedPeersQueryState } from "./connectedPeersQuery";
import { NetworkOrbit } from "./globe/NetworkOrbit";

function currentIdentity(): string | null {
  const load = canonicalStore.getState().loadState;
  if (appLockCovers(appLockStore.getState()) || load.kind !== "ready" ||
    load.snapshot.account.state !== "ready" || load.snapshot.account.backupPending) return null;
  const account = load.snapshot.account;
  return connectedBindingKey({ accountId: account.accountId, localDeviceId: account.deviceId,
    localDeviceGeneration: account.deviceGeneration });
}
function subscribeIdentity(listener: () => void) {
  const canonical = canonicalStore.subscribe(listener), lock = appLockStore.subscribe(listener);
  return () => { canonical(); lock(); };
}

export function ConnectedPeers({ binding, devices }: { binding: ConnectedPeerBinding; devices: readonly DeviceSnapshot[] }) {
  const { messages } = useI18n();
  const key = connectedBindingKey(binding);
  const query = useMemo(() => createConnectedPeersQuery(binding, { read: getConnectedPeers,
    identity: currentIdentity, subscribeIdentity, visible: () => document.visibilityState !== "hidden" }), [key]);
  const state = useSyncExternalStore(query.subscribe, query.getSnapshot, query.getSnapshot);
  useEffect(() => {
    query.start();
    let timer: ReturnType<typeof setInterval> | null = null;
    const visible = () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
      if (document.visibilityState !== "hidden") {
        void query.refresh(); timer = setInterval(() => void query.refresh(), 5_000);
      }
    };
    visible(); document.addEventListener("visibilitychange", visible);
    return () => { if (timer !== null) clearInterval(timer); document.removeEventListener("visibilitychange", visible); query.stop(); };
  }, [query]);
  const contacts = useCanonicalStore((canonical) => canonical.loadState.kind === "ready" &&
    canonical.loadState.snapshot.account.state === "ready"
    ? canonical.loadState.snapshot.account.contacts : null);
  const contactName = (accountId: string) =>
    contacts?.find((contact) => contact.accountId === accountId)?.profile?.displayName ?? null;
  const local = devices.find((device) => device.isLocal);
  const youLabel = local?.name ?? messages.devices.localDevice;
  const offlineDevices = useMemo(() => {
    const online = new Set((state.snapshot?.peers ?? []).filter((peer) => peer.isSibling).map((peer) => peer.deviceId));
    return devices.filter((device) => !device.isLocal && device.status === "active" && !online.has(device.deviceId))
      .map((device) => ({ id: device.deviceId, label: deviceDisplayName(device, devices, messages.devices) }));
  }, [devices, state.snapshot, messages.devices]);
  return <ConnectedPeersView state={state} contactName={contactName} youLabel={youLabel} offlineDevices={offlineDevices}
    onRefresh={() => void query.refresh(true)} />;
}

const NO_OFFLINE: readonly { id: string; label: string }[] = [];

export function ConnectedPeersView({ state, contactName = () => null, onRefresh, youLabel = "", offlineDevices = NO_OFFLINE }: {
  state: ConnectedPeersQueryState; contactName?: (accountId: string) => string | null;
  onRefresh(): void;
  youLabel?: string;
  offlineDevices?: readonly { id: string; label: string }[];
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const snapshot = state.snapshot;
  const names = snapshot === null ? null : connectedPeerNames(snapshot, text, contactName);
  return <HomePanel id="connected-peers-heading" panel="connections" icon={<Network size={16} />}
    title={text.connectedTitle}
    // Never disabled: a poll or a press in flight must not drop the keyboard focus on it.
    meta={<HubButton variant="ghost" size="sm" icon={<RefreshCw size={16} aria-hidden="true" />}
      onClick={onRefresh}>{text.connectedRefresh}</HubButton>}
  ><div data-scope="connected-peers" data-part="root"
    className="hub-has-scope hub-scope-connected-peers hub-has-part hub-part-root"
  >
    <p className="connected-peers-status" aria-live="polite" aria-atomic="true">
      {state.refreshing ? text.connectedUpdating : snapshot === null ?
        (state.errorCode === null ? text.connectedLoading : text.connectedReadFailed) :
        snapshot.available ? text.connectedCount(snapshot.peers.length, snapshot.partial) : text.connectedUnavailable}
    </p>
    {state.errorCode !== null && <HubCallout tone="warning" title={text.connectedReadFailed}>
      {text.connectedRetryHint}
    </HubCallout>}
    {snapshot === null && state.errorCode === null && <HubSkeletonGroup label={text.connectedLoading}>
      <HubSkeleton shape="rect" className="connected-peers-placeholder" />
    </HubSkeletonGroup>}
    {snapshot?.available === false && <p>{text.connectedUnavailableHint}</p>}
    {snapshot?.available === true && names !== null && <>
      <NetworkOrbit snapshot={snapshot} names={names} youLabel={youLabel} offlineDevices={offlineDevices} />
      {snapshot.partial && <p data-type="caption">{text.connectedPartial}</p>}
      {snapshot.peers.length === 0 ? !snapshot.partial && <p>{text.connectedEmpty}</p> :
        <ul className="connected-peers-list">{snapshot.peers.map((peer) => <li key={peer.endpointId}>
          <strong data-type="author" data-user-text="">{names?.get(peer.endpointId)}</strong>
          <span data-type="caption">{connectedPeerPath(peer, text)} · {text.connectedConnections(peer.connectionCount)}
            {peer.rttMs !== null && " · " + text.connectedRtt(peer.rttMs)}</span>
        </li>)}</ul>}
      <p data-type="caption">{text.connectedCaptured}: {formatDateTime(snapshot.capturedAtMs, localeTag)}</p>
    </>}
  </div></HomePanel>;
}
