import { useEffect, useMemo, useSyncExternalStore } from "react";
import { RefreshCw } from "lucide-react";
import { getConnectedPeers, type ConnectedPeerBinding } from "../../bridge/connectedPeersBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { useDecor } from "../../shared/theme/decorSlots";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import { connectedBindingKey, connectedPeerName, connectedPeerPath, connectedPeersMap } from "./connectedPeersModel";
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
  return <ConnectedPeersView state={state} onRefresh={() => void query.refresh(true)} />;
}

export function ConnectedPeersView({ state, onRefresh }: { state: ConnectedPeersQueryState; onRefresh(): void }) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const LinkMap = useDecor("LinkMap");
  const snapshot = state.snapshot;
  const map = snapshot === null ? null : connectedPeersMap(snapshot, text);
  return <section data-scope="connected-peers" data-part="root" aria-labelledby="connected-peers-heading"
    className="hub-has-scope hub-scope-connected-peers hub-has-part hub-part-root"
  >
    <div className="device-section-heading">
      <div><h2 id="connected-peers-heading">{text.connectedTitle}</h2><p>{text.connectedDescription}</p></div>
      {/* Never disabled: a poll or a press in flight must not drop the keyboard focus on it. */}
      <HubButton variant="quiet" size="compact" icon={<RefreshCw size={15} aria-hidden="true" />}
        onClick={onRefresh}>{text.connectedRefresh}</HubButton>
    </div>
    <p className="connected-peers-status" aria-live="polite" aria-atomic="true">
      {state.refreshing ? text.connectedUpdating : snapshot === null ?
        (state.errorCode === null ? text.connectedLoading : text.connectedReadFailed) :
        snapshot.available ? text.connectedCount(snapshot.peers.length, snapshot.partial) : text.connectedUnavailable}
    </p>
    {state.errorCode !== null && <HubCallout tone="warning" title={text.connectedReadFailed}>
      {text.connectedRetryHint}
    </HubCallout>}
    {snapshot === null && state.errorCode === null && <HubSkeletonGroup label={text.connectedLoading}>
      <HubSkeleton shape="panel" className="connected-peers-placeholder" />
    </HubSkeletonGroup>}
    {snapshot?.available === false && <p>{text.connectedUnavailableHint}</p>}
    {snapshot?.available === true && map !== null && <>
      <div className="device-map-canvas connected-peers-map"><LinkMap nodes={map.nodes} edges={map.edges} layout="centre" /></div>
      {snapshot.partial && <p data-type="caption">{text.connectedPartial}</p>}
      {snapshot.peers.length === 0 ? !snapshot.partial && <p>{text.connectedEmpty}</p> :
        <ul className="connected-peers-list">{snapshot.peers.map((peer) => <li key={peer.endpointId}>
          <strong lang={userTextLang(connectedPeerName(peer, text))}>{connectedPeerName(peer, text)}</strong>
          <span>{connectedPeerPath(peer, text)} · {text.connectedConnections(peer.connectionCount)}
            {peer.rttMs !== null && " · " + text.connectedRtt(peer.rttMs)}</span>
        </li>)}</ul>}
      <p data-type="caption">{text.connectedCaptured}: {formatDateTime(snapshot.capturedAtMs, localeTag)}</p>
    </>}
  </section>;
}
