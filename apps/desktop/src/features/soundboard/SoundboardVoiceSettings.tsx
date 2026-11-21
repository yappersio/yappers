// The voice settings' Soundboard group (design 2026-11-18 soundboard.md 6.5): the master mute
// and volume (the call bar's mute is the same value), and for each person in the current call a
// mute and a volume for their sounds only, apart from their voice's own volume. A deafened
// listener hears no sounds; the values still show.

import { Volume2, VolumeX } from "lucide-react";

import { MAX_SOUNDBOARD_GAIN_PERCENT } from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { VOLUME_STEP_PERCENT } from "../scopedSpaces/scopedVoicePeerVolumes";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import { DEFAULT_SOUNDBOARD_SETTINGS, useSoundboardAccount, useSoundboardStore } from "./soundboardStore";
import { useSoundboardActions } from "./useSoundboard";

export function SoundboardVoiceSettings() {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  useSoundboardAccount(useLocalAccountId());
  const settings = useSoundboardStore((state) => state.settings);
  const actions = useSoundboardActions();
  const others = useSoundboardStore((state) => state.callPeople);

  return (
    <section className="soundboard-settings" aria-label={text.open}>
      <h3 className="soundboard-settings-title">{text.open}</h3>
      <HubSwitch size="sm" label={text.mute} checked={settings.muted}
        onCheckedChange={(muted) => actions.setMuted(muted)} />
      <HubSlider label={text.volume} value={settings.gainPercent} min={0} max={MAX_SOUNDBOARD_GAIN_PERCENT}
        step={VOLUME_STEP_PERCENT} format={text.volumeValue} disabled={settings.muted}
        onValueChange={(value) => actions.setGain(value, false)}
        onValueCommit={(value) => actions.setGain(value, true)} />
      {others.length > 0 && (
        <div className="soundboard-settings-people" role="group" aria-label={text.peopleSounds}>
          <span className="soundboard-settings-label">{text.peopleSounds}</span>
          {others.map((person) => {
            const setting = settings.peers[person.accountId] ?? DEFAULT_SOUNDBOARD_SETTINGS;
            const peer = { muted: setting.muted, gainPercent: setting.gainPercent };
            return (
              <div key={person.accountId} className="soundboard-settings-person">
                <span className="soundboard-settings-name" dir="auto" data-user-text="">{person.name}</span>
                <HubIconButton size="sm" pressed={peer.muted}
                  label={peer.muted ? text.peerUnmuteOf(person.name) : text.peerMuteOf(person.name)}
                  icon={peer.muted ? <VolumeX size={16} /> : <Volume2 size={16} />}
                  onClick={() => actions.setPeer(person.accountId, { ...peer, muted: !peer.muted }, true)} />
                <HubSlider className="soundboard-settings-slider" label={text.peerVolumeOf(person.name)}
                  value={peer.gainPercent} min={0} max={MAX_SOUNDBOARD_GAIN_PERCENT} step={VOLUME_STEP_PERCENT}
                  format={text.volumeValue} disabled={peer.muted}
                  onValueChange={(value) => actions.setPeer(person.accountId, { ...peer, gainPercent: value }, false)}
                  onValueCommit={(value) => actions.setPeer(person.accountId, { ...peer, gainPercent: value }, true)} />
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
