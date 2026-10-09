import { useEffect, useState, type ReactNode } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { DEFAULT_PEER_VOLUME, loadScopedVoicePeerVolumes, peerVolumeSender, scopedVoicePeerVolumesStore, usePeerVolume, useScopedVoicePeerVolumesStore } from "../features/scopedSpaces/scopedVoicePeerVolumes";

/** Same account-owned volume sender as the desktop menu, presented with phone controls. */
export function MobileVoicePeer({ accountId, peerAccountId, name, children, className }: {
  accountId: string; peerAccountId: string; name: string; children: ReactNode; className?: string;
}) {
  const { messages } = useI18n(); const text = messages.voice;
  const [open, setOpen] = useState(false);
  const volume = usePeerVolume(peerAccountId);
  const failure = useScopedVoicePeerVolumesStore(state => state.failures[peerAccountId] ?? null);
  const status = useScopedVoicePeerVolumesStore(state => state.status);
  const known = useScopedVoicePeerVolumesStore(state => state.accountId === accountId);
  useEffect(() => { if (open && scopedVoicePeerVolumesStore.getState().status !== "ready" && scopedVoicePeerVolumesStore.getState().status !== "loading") void loadScopedVoicePeerVolumes(); }, [open]);
  function current() {
    const load = canonicalStore.getState().loadState;
    return load.kind === "ready" && load.snapshot.account.state === "ready" && load.snapshot.account.accountId === accountId && scopedVoicePeerVolumesStore.getState().accountId === accountId && scopedVoicePeerVolumesStore.getState().status === "ready";
  }
  const latest = () => scopedVoicePeerVolumesStore.getState().volumes[peerAccountId] ?? DEFAULT_PEER_VOLUME;
  return <>
    <button type="button" className={className} aria-label={text.participantActions(name)} onClick={() => setOpen(true)}>{children}</button>
    {known && volume.muted && <small>{text.mutedForMe}</small>}
    <HubDialog open={open} onClose={() => setOpen(false)} size="sm" title={text.participantActions(name)} closeLabel={messages.common.close}>
      <label className="mobile-voice-peer-volume">{text.participantVolume}{known && status === "ready" ? `: ${text.participantVolumeValue(volume.gainPercent)}` : ""}
        <input type="range" min={0} max={200} step={5} value={known ? volume.gainPercent : 100} disabled={!known || status !== "ready"}
          onChange={event => { if (current()) peerVolumeSender.set(peerAccountId, { ...latest(), gainPercent: Number(event.target.value) }, false); }}
          onPointerUp={() => { if (current()) peerVolumeSender.set(peerAccountId, latest(), true); }}
          onKeyUp={() => { if (current()) peerVolumeSender.set(peerAccountId, latest(), true); }} />
      </label>
      <HubButton variant="secondary" disabled={!known || status !== "ready"} onClick={() => { if (current()) peerVolumeSender.set(peerAccountId, { ...latest(), muted: !latest().muted }, true); }}>{known && volume.muted ? text.unmuteForMe : text.muteForMe}</HubButton>
      {status === "error" && <><p role="alert">{text.volumeRefused}</p><HubButton variant="secondary" onClick={() => void loadScopedVoicePeerVolumes()}>{messages.home.retryAction}</HubButton></>}
      {failure && <p role="alert">{failure === "scoped_storage_unavailable" ? text.volumeNotKept : text.volumeRefused}</p>}
    </HubDialog>
  </>;
}
