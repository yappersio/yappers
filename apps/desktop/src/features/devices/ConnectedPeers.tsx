import { useEffect, useMemo, useSyncExternalStore } from "react";
import { Network, RefreshCw, Server } from "lucide-react";
import { getConnectedPeers, type ConnectedPeerBinding } from "../../bridge/connectedPeersBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HomePanel } from "../home/HomePanel";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import {
  connectedBindingKey, connectedPeerGroups, connectedPeerNames, connectedPeerPath, connectedPeersMap,
} from "./connectedPeersModel";
import { createConnectedPeersQuery, type ConnectedPeersQueryState } from "./connectedPeersQuery";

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

export function ConnectedPeers({ binding }: { binding: ConnectedPeerBinding }) {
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
  return <ConnectedPeersView state={state} contactName={contactName}
    onRefresh={() => void query.refresh(true)} />;
}

export function ConnectedPeersView({ state, contactName = () => null, onRefresh }: {
  state: ConnectedPeersQueryState; contactName?: (accountId: string) => string | null;
  onRefresh(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const LinkMap = useDecor("LinkMap");
  const snapshot = state.snapshot;
  const groups = snapshot === null ? null : connectedPeerGroups(snapshot);
  const names = snapshot === null ? null : connectedPeerNames(snapshot, text, contactName);
  const map = snapshot === null || names === null ? null : connectedPeersMap(snapshot, text, names);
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
        snapshot.available ? text.connectedCount(groups?.people.length ?? 0, snapshot.partial) : text.connectedUnavailable}
    </p>
    {state.errorCode !== null && <HubCallout tone="warning" title={text.connectedReadFailed}>
      {text.connectedRetryHint}
    </HubCallout>}
    {snapshot === null && state.errorCode === null && <HubSkeletonGroup label={text.connectedLoading}>
      <HubSkeleton shape="rect" className="connected-peers-placeholder" />
    </HubSkeletonGroup>}
    {snapshot?.available === false && <p>{text.connectedUnavailableHint}</p>}
    {snapshot?.available === true && map !== null && <>
      <div className="device-map-canvas connected-peers-map"><LinkMap nodes={map.nodes} edges={map.edges} layout="centre" /></div>
      {snapshot.partial && <p data-type="caption">{text.connectedPartial}</p>}
      {snapshot.peers.length === 0 ? !snapshot.partial && <p>{text.connectedEmpty}</p> : <>
        {groups !== null && groups.people.length > 0 &&
          <ul className="connected-peers-list">{groups.people.map((peer) => <li key={peer.endpointId}
            data-kind={peer.kind}>
            <strong data-type="author" data-user-text="">{names?.get(peer.endpointId)}</strong>
            <span data-type="caption">{connectedPeerPath(peer, text)} · {text.connectedConnections(peer.connectionCount)}
              {peer.rttMs !== null && " · " + text.connectedRtt(peer.rttMs)}</span>
          </li>)}</ul>}
        {groups !== null && groups.servers.length > 0 &&
          <section className="connected-peers-servers" data-part="servers">
            <h3 className="connected-peers-servers-title" data-type="caption">
              <Server size={14} aria-hidden="true" /> {text.connectedServersTitle}
            </h3>
            <ul className="connected-peers-list">{groups.servers.map((peer) => <li key={peer.endpointId}
              data-kind={peer.kind}>
              <strong data-type="author" data-user-text="">{names?.get(peer.endpointId)}</strong>
              <span data-type="caption">{connectedPeerPath(peer, text)} · {text.connectedConnections(peer.connectionCount)}
                {peer.rttMs !== null && " · " + text.connectedRtt(peer.rttMs)}</span>
            </li>)}</ul>
          </section>}
      </>}
      <p data-type="caption">{text.connectedCaptured}: {formatDateTime(snapshot.capturedAtMs, localeTag)}</p>
    </>}
  </div></HomePanel>;
}
