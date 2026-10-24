import { useEffect, useState, type ReactNode } from "react";
import { MAX_VOICE_PEER_GAIN_PERCENT } from "../bridge/scopedVoiceBridge";
import { useI18n } from "../i18n/I18nProvider";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubSlider } from "../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../shared/ui/primitive/HubSwitch";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { DEFAULT_PEER_VOLUME, VOLUME_STEP_PERCENT, loadScopedVoicePeerVolumes, peerVolumeSender, scopedVoicePeerVolumesStore, usePeerVolume, useScopedVoicePeerVolumesStore } from "../features/scopedSpaces/scopedVoicePeerVolumes";

/**
 * Same account-owned volume sender as the desktop menu, presented with phone controls: the
 * look's own slider (Volume left, the range and its value right) and Mute for me as a switch
 * row. `children` is what opens it; without children the button is the whole card it sits in
 * (`mobile-voice-person-hit`), named by its label.
 */
export function MobileVoicePeer({ accountId, peerAccountId, name, children, className }: {
  accountId: string; peerAccountId: string; name: string; children?: ReactNode; className?: string;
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
  const ready = known && status === "ready";
  return <>
    <button type="button" className={className} aria-label={text.participantActions(name)} onClick={() => setOpen(true)}>{children}</button>
    {known && volume.muted && <small className="mobile-voice-muted-for-me">{text.mutedForMe}</small>}
    <HubDialog open={open} onClose={() => setOpen(false)} size="sm" title={text.participantActions(name)} closeLabel={messages.common.close}>
      <div className="mobile-voice-peer-rows">
        <HubSlider className="mobile-voice-peer-volume" label={text.participantVolume} format={text.participantVolumeValue}
          value={ready ? volume.gainPercent : DEFAULT_PEER_VOLUME.gainPercent} min={0} max={MAX_VOICE_PEER_GAIN_PERCENT} step={VOLUME_STEP_PERCENT} disabled={!ready}
          onValueChange={gainPercent => { if (current()) peerVolumeSender.set(peerAccountId, { ...latest(), gainPercent }, false); }}
          onValueCommit={gainPercent => { if (current()) peerVolumeSender.set(peerAccountId, { ...latest(), gainPercent }, true); }} />
        <HubSwitch label={text.muteForMe} checked={known && volume.muted} disabled={!ready}
          onCheckedChange={muted => { if (current()) peerVolumeSender.set(peerAccountId, { ...latest(), muted }, true); }} />
      </div>
      {status === "error" && <><p role="alert">{text.volumeRefused}</p><HubButton variant="secondary" onClick={() => void loadScopedVoicePeerVolumes()}>{messages.home.retryAction}</HubButton></>}
      {failure && <p role="alert">{failure === "scoped_storage_unavailable" ? text.volumeNotKept : text.volumeRefused}</p>}
    </HubDialog>
  </>;
}
