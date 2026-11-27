// The Devices page's network view: one large live map (the connection orbit) with its HUD and a
// live activity log, and beside it this device's card and the connection list. Everything shown
// is what this device observes; no address or place ever appears.

import "../../mobile/MobileDevices.css";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Network, RadioTower, RefreshCw } from "lucide-react";
import { getConnectedPeers, type ConnectedPeer, type ConnectedPeerBinding, type ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import type { DeviceSnapshot } from "../../bridge/backend";
import { listenForDmTyping } from "../../bridge/dmTypingBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { BUILD_VERSION } from "../../app/shell/buildInfo";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HomePanel } from "../home/HomePanel";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import { connectedBindingKey, connectedPeerNames, connectedPeerPath } from "./connectedPeersModel";
import { createConnectedPeersQuery, type ConnectedPeersQueryState } from "./connectedPeersQuery";
import { deviceDisplayName, deviceTargetKey, orderedDevices, type DeviceTarget } from "./deviceModel";
import { DeviceStateCue } from "./DeviceStateCue";
import { ORBIT_RELAYS } from "./globe/globeModel";
import { NetworkOrbit, type OrbitController } from "./globe/NetworkOrbit";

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

export function ConnectedPeers({ binding, devices, selected = null, onSelect = () => {} }: {
  binding: ConnectedPeerBinding;
  devices: readonly DeviceSnapshot[];
  selected?: DeviceTarget | null;
  onSelect?(target: DeviceTarget): void;
}) {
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
  const contactName = useCallback((accountId: string) =>
    contacts?.find((contact) => contact.accountId === accountId)?.profile?.displayName ?? null, [contacts]);
  const privacy = useConnectionPrivacy().settings?.connectionPrivacy ?? null;
  const local = devices.find((device) => device.isLocal);
  const youLabel = local?.name ?? messages.devices.localDevice;
  const offlineDevices = useMemo(() => {
    const online = new Set((state.snapshot?.peers ?? []).filter((peer) => peer.isSibling).map((peer) => peer.deviceId));
    return devices.filter((device) => !device.isLocal && device.status === "active" && !online.has(device.deviceId))
      .map((device) => ({ id: device.deviceId, label: deviceDisplayName(device, devices, messages.devices) }));
  }, [devices, state.snapshot, messages.devices]);
  return <ConnectedPeersView state={state} contactName={contactName} youLabel={youLabel} offlineDevices={offlineDevices}
    platform={local?.platform ?? null} privateMode={privacy === null ? null : privacy === "private"}
    devices={devices} selected={selected} onSelect={onSelect}
    onRefresh={() => void query.refresh(true)} />;
}

interface LogLine { id: number; at: number; direction: "in" | "out"; name: string; what: string; path: string }

const NO_CONTACT = () => null;
const NO_OFFLINE: readonly { id: string; label: string }[] = [];
const NO_DEVICES: readonly DeviceSnapshot[] = [];

function relayed(peer: ConnectedPeer): boolean {
  return !peer.paths.includes("direct") && peer.paths.includes("relayed");
}

/** Pings out and back to each connected peer on every refresh (timed by its round trip) and the
 *  friends' typing events, as packets on the map and lines in the log. */
function useActivity(snapshot: ConnectedPeersSnapshot | null, names: ReadonlyMap<string, string> | null,
  controller: { current: OrbitController | null }, text: { logPing: string; logEcho: string; logTyping: string;
    orbitDirect: string; orbitRelayVia(host: string): string }) {
  const [lines, setLines] = useState<LogLine[]>([]);
  const next = useRef(0);
  const peersRef = useRef<{ snapshot: ConnectedPeersSnapshot | null; names: ReadonlyMap<string, string> | null }>({ snapshot, names });
  peersRef.current = { snapshot, names };
  const pathOf = (peer: ConnectedPeer) => relayed(peer) ? text.orbitRelayVia(ORBIT_RELAYS[0]!.id) : text.orbitDirect;
  const add = (peer: ConnectedPeer, direction: "in" | "out", what: string) => {
    controller.current?.packet(peer.endpointId, direction);
    const name = peersRef.current.names?.get(peer.endpointId) ?? "";
    setLines((current) => [...current.slice(-6), { id: next.current++, at: Date.now(), direction, name, what,
      path: `${pathOf(peer)}${peer.rttMs === null ? "" : ` · ${peer.rttMs} ms`}` }]);
  };
  useEffect(() => {
    if (snapshot === null) return;
    const timers: ReturnType<typeof setTimeout>[] = [];
    snapshot.peers.forEach((peer, index) => {
      timers.push(setTimeout(() => {
        add(peer, "out", text.logPing);
        timers.push(setTimeout(() => add(peer, "in", text.logEcho), 900 + Math.min(1500, peer.rttMs ?? 120)));
      }, index * 300));
    });
    return () => { for (const timer of timers) clearTimeout(timer); };
  }, [snapshot]);
  useEffect(() => {
    let unlisten: (() => void) | null = null, stopped = false;
    void listenForDmTyping((event) => {
      if (!event.active) return;
      const peer = peersRef.current.snapshot?.peers.find((candidate) => candidate.accountId === event.peerAccountId);
      if (peer !== undefined) add(peer, "in", text.logTyping);
    }).then((off) => { if (stopped) off(); else unlisten = off; }).catch(() => {});
    return () => { stopped = true; unlisten?.(); };
  }, []);
  return lines;
}

export function ConnectedPeersView({ state, contactName = NO_CONTACT, onRefresh, youLabel = "", offlineDevices = NO_OFFLINE,
  platform = null, privateMode = null, devices = NO_DEVICES, selected = null, onSelect = () => {} }: {
  state: ConnectedPeersQueryState; contactName?: (accountId: string) => string | null;
  onRefresh(): void;
  youLabel?: string;
  offlineDevices?: readonly { id: string; label: string }[];
  platform?: string | null;
  privateMode?: boolean | null;
  devices?: readonly DeviceSnapshot[];
  selected?: DeviceTarget | null;
  onSelect?(target: DeviceTarget): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const snapshot = state.snapshot;
  const names = useMemo(() => snapshot === null ? null : connectedPeerNames(snapshot, text, contactName),
    [snapshot, text, contactName]);
  const controller = useRef<OrbitController | null>(null);
  const lines = useActivity(snapshot, names, controller, text);
  const peers = snapshot?.available === true ? snapshot.peers : [];
  const direct = peers.filter((peer) => !relayed(peer)).length;
  const archived = orderedDevices(devices).filter((device) => device.status === "revoked" && !device.isLocal);
  const time = (at: number) => new Date(at).toLocaleTimeString(localeTag, { hour12: false });

  const status = <p className="connected-peers-status" aria-live="polite" aria-atomic="true">
    {state.refreshing ? text.connectedUpdating : snapshot === null ?
      (state.errorCode === null ? text.connectedLoading : text.connectedReadFailed) :
      snapshot.available ? text.connectedCount(snapshot.peers.length, snapshot.partial) : text.connectedUnavailable}
  </p>;

  return <div data-scope="devices-network" data-part="root"
    className="devices-network hub-has-scope hub-scope-devices-network hub-has-part hub-part-root"
  >
    <HomePanel id="device-map-title" panel="device-map" icon={<RadioTower size={16} />} title={text.fieldTitle}
      meta={<HubButton variant="ghost" size="sm" icon={<RefreshCw size={16} aria-hidden="true" />}
        onClick={onRefresh}>{text.connectedRefresh}</HubButton>}
    >
      <div className="devices-network-stage">
        {state.errorCode !== null && <HubCallout tone="warning" title={text.connectedReadFailed}>
          {text.connectedRetryHint}
        </HubCallout>}
        {snapshot === null && state.errorCode === null && <HubSkeletonGroup label={text.connectedLoading}>
          <HubSkeleton shape="rect" className="connected-peers-placeholder" />
        </HubSkeletonGroup>}
        {snapshot?.available === false && <p>{text.connectedUnavailableHint}</p>}
        {snapshot?.available === true && names !== null && <>
          <NetworkOrbit snapshot={snapshot} names={names} youLabel={youLabel} offlineDevices={offlineDevices}
            controller={controller} />
          <div className="devices-network-hud" data-corner="top-start" aria-hidden="true">
            <span>{text.hudYou} · <b data-user-text="">{youLabel}</b></span>
            <span>{platform ?? ""}{platform !== null ? " · " : ""}{BUILD_VERSION}</span>
          </div>
          <div className="devices-network-hud" data-corner="top-end" aria-hidden="true">
            <span><b>{text.hudConnected(peers.length)}</b> · {text.hudRelays(ORBIT_RELAYS.length)}</span>
            <span>{text.hudAbstract}</span>
          </div>
          <div className="devices-network-hud devices-network-legend" data-corner="bottom-start" aria-hidden="true">
            <span><i data-line="direct" />{text.legendDirect}</span>
            <span><i data-line="relay" />{text.legendRelay}</span>
          </div>
          <ol className="devices-network-log" data-corner="bottom-end" aria-hidden="true">
            {lines.map((line) => <li key={line.id}>
              <time>{time(line.at)}</time> <span data-direction={line.direction}>{line.direction === "in" ? "←" : "→"}</span>{" "}
              <span data-user-text="">{line.name}</span> · {line.what} · {line.path}
            </li>)}
          </ol>
        </>}
      </div>
      {snapshot?.partial === true && <p data-type="caption">{text.connectedPartial}</p>}
    </HomePanel>

    <div className="devices-network-side">
      <HomePanel id="devices-this-device" panel="devices" icon={<RadioTower size={16} />} title={text.networkThisDevice}>
        <dl className="devices-network-facts">
          <dt>{text.networkDevice}</dt>
          <dd data-user-text="">{youLabel}{platform !== null ? ` · ${platform}` : ""} · {BUILD_VERSION}</dd>
          {privateMode !== null && <><dt>{text.networkPrivacy}</dt><dd>{text.networkPrivacyState(privateMode)}</dd></>}
          <dt>{text.networkLinks}</dt>
          <dd>{text.networkLinksValue(direct, peers.length - direct)}</dd>
        </dl>
      </HomePanel>

      <HomePanel id="connected-peers-heading" panel="connections" icon={<Network size={16} />} title={text.connectedTitle}>
        <div data-scope="connected-peers" data-part="root"
          className="hub-has-scope hub-scope-connected-peers hub-has-part hub-part-root"
        >
          {status}
          {snapshot?.available === true && <>
            {snapshot.peers.length === 0 ? !snapshot.partial && <p>{text.connectedEmpty}</p> :
              <ul className="connected-peers-list">{snapshot.peers.map((peer) => <li key={peer.endpointId}
                data-path={relayed(peer) ? "relay" : "direct"}>
                <span className="connected-peers-dot" aria-hidden="true" />
                <span className="connected-peers-name">
                  <strong data-type="author" data-user-text="">{names?.get(peer.endpointId)}</strong>
                  <span data-type="caption">{connectedPeerPath(peer, text)} · {text.connectedConnections(peer.connectionCount)}</span>
                </span>
                <span className="connected-peers-rtt">{peer.rttMs === null ? "—" : text.orbitRtt(peer.rttMs)}</span>
              </li>)}</ul>}
            {offlineDevices.length > 0 && <ul className="connected-peers-list" data-offline="">
              {offlineDevices.map((device) => <li key={device.id} data-path="offline">
                <span className="connected-peers-dot" aria-hidden="true" />
                <span className="connected-peers-name">
                  <strong data-type="author" data-user-text="">{device.label}</strong>
                  <span data-type="caption">{text.orbitOffline}</span>
                </span>
                <span className="connected-peers-rtt">—</span>
              </li>)}
            </ul>}
            <p data-type="caption">{text.connectedCaptured}: {formatDateTime(snapshot.capturedAtMs, localeTag)}</p>
          </>}
          {archived.length > 0 && <div className="device-map-archive" aria-labelledby="device-map-archive-title">
            <span id="device-map-archive-title" data-type="section-label">{text.archiveTitle}</span>
            <ul>{archived.map((device) => <li key={deviceTargetKey(device)}>
              <button type="button" className="device-map-archive-item" data-type="caption"
                data-focus-origin="device-trigger" data-focus-target={`device:${deviceTargetKey(device)}`}
                data-selected={selected !== null && selected.deviceId === device.deviceId &&
                  selected.deviceGeneration === device.deviceGeneration ? "" : undefined}
                onClick={() => onSelect({ deviceId: device.deviceId, deviceGeneration: device.deviceGeneration })}
                aria-label={text.openDetails(deviceDisplayName(device, devices, text))}
              >
                <strong data-user-text="">{deviceDisplayName(device, devices, text)}</strong>
                <DeviceStateCue status={device.status} />
              </button>
            </li>)}</ul>
          </div>}
        </div>
      </HomePanel>
    </div>
  </div>;
}

