// Space settings > Sounds (design 2026-11-18 soundboard.md 6.4), for a `manage_sounds` holder:
// the pack's sounds (at most 48) with their emoji, name, length, size and who added them, each
// with Edit and Remove; Add sound opens the upload dialog, and turns off at 48 with the reason.
// Removing asks first, naming the sound. A switch under the head says whether members may play
// their own sounds ("My sounds") in the Space's calls; it is on unless the Space turned it off.
// A group's settings and the call panel's Manage sounds open the same section in a dialog
// (`SpaceSoundsDialog`).

import { AudioLines, Headphones, Pencil, Plus, Square, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import {
  scopedRemoveSpaceSound,
  scopedSetSpacePersonalSounds,
  SPACE_SOUND_PACK_MAX,
  type SpaceSound,
} from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { scopedAuthor } from "../scopedSpaces/scopedTimelineAdapter";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import { useScopedNaming } from "../scopedSpaces/useScopedNaming";
import { SoundUploadDialog } from "./SoundUploadDialog";
import { personalSoundsAllowed, soundRefKey } from "./soundboardModel";
import {
  fetchSpaceSound,
  loadSpacePack,
  loadSpacePersonalSounds,
  previewSound,
  soundboardFailure,
  soundboardStore,
  stopPreview,
  useSoundboardAccount,
  useSoundboardStore,
} from "./soundboardStore";
import { failureToast, useSoundPlace } from "./useSoundboard";

const NO_SOUNDS: readonly SpaceSound[] = [];

export function SpaceSoundsSection({ spaceId }: { spaceId: string }) {
  const { messages, localeTag } = useI18n();
  const text = messages.voice.soundboard;
  const confirm = useConfirm();
  useSoundboardAccount(useLocalAccountId());
  const naming = useScopedNaming(spaceId);
  const place = useSoundPlace(spaceId);
  const entry = useSoundboardStore((state) => state.spacePacks[spaceId]);
  const sounds = entry?.sounds ?? NO_SOUNDS;
  const [editing, setEditing] = useState<SpaceSound | "new" | null>(null);
  const previewing = useSoundboardStore((state) => state.previewing);
  const personalAllowed = useSoundboardStore((state) =>
    personalSoundsAllowed({ kind: "space", spaceId }, state.personalAllowed));
  const [savingPersonal, setSavingPersonal] = useState(false);
  useEffect(() => {
    void loadSpacePack(spaceId);
    void loadSpacePersonalSounds(spaceId);
  }, [spaceId]);
  // A preview from this list stops when the section closes.
  useEffect(() => () => {
    if (soundboardStore.getState().previewing !== null) void stopPreview();
  }, []);
  useEffect(() => {
    if (previewing === null) return undefined;
    const timer = window.setTimeout(() => {
      if (soundboardStore.getState().previewing === previewing) soundboardStore.setState({ previewing: null });
    }, Math.max(0, previewing.untilMs - Date.now()));
    return () => window.clearTimeout(timer);
  }, [previewing]);

  /** Previews a sound on this device, downloading its clip first when needed; a second press stops it. */
  async function togglePreview(sound: SpaceSound, playing: boolean) {
    if (playing) {
      failureToast(text, await stopPreview());
      return;
    }
    if (!sound.available) {
      const failure = await fetchSpaceSound(spaceId, sound.soundId);
      if (failure !== null) {
        failureToast(text, failure);
        return;
      }
    }
    failureToast(text, await previewSound({ kind: "space", spaceId, soundId: sound.soundId }));
  }

  /** Turns members' own sounds on or off here; the switch shows the value read back after. */
  async function setPersonal(allowed: boolean) {
    setSavingPersonal(true);
    try {
      await scopedSetSpacePersonalSounds(spaceId, allowed);
    } catch (error) {
      failureToast(text, soundboardFailure(error));
    }
    await loadSpacePersonalSounds(spaceId);
    setSavingPersonal(false);
  }

  const full = sounds.length >= SPACE_SOUND_PACK_MAX;
  const number = (value: number) => new Intl.NumberFormat(localeTag, { maximumFractionDigits: 1 }).format(value);

  async function remove(sound: SpaceSound) {
    await confirm({
      title: text.removeTitle(sound.name),
      titleWrap: true,
      description: text.removeDetail,
      confirmLabel: text.removeConfirm,
      tone: "danger",
      target: {
        key: `space-sound:${spaceId}:${sound.soundId}`,
        isCurrent: () =>
          soundboardStore.getState().spacePacks[spaceId]?.sounds.some((candidate) => candidate.soundId === sound.soundId) ?? false,
      },
      action: async () => {
        try {
          await scopedRemoveSpaceSound(spaceId, sound.soundId);
        } catch (error) {
          return { ok: false, message: text.errorMessage(soundboardFailure(error).code) };
        }
        toast.show({ tone: "positive", title: text.removed, owner: "soundboard", dedupeKey: `space-sound-removed:${spaceId}` });
        void loadSpacePack(spaceId);
        return { ok: true };
      },
    });
  }

  let list;
  if (sounds.length === 0 && (entry === undefined || entry.status === "loading" || entry.status === "idle")) {
    list = <HubLoading size="panel" label={messages.common.loading} />;
  } else if (sounds.length === 0 && entry?.status === "error") {
    list = <HubEmptyState size="inline" title={text.loadFailed}
      actions={<HubButton size="sm" variant="secondary" onClick={() => void loadSpacePack(spaceId)}>{text.retry}</HubButton>} />;
  } else if (sounds.length === 0) {
    list = <HubEmptyState size="inline" title={text.emptySpace} />;
  } else {
    list = (
      <ul className="space-sounds-list" aria-label={messages.spaceAdmin.sectionTitles.sounds}>
        {sounds.map((sound) => {
          const meta = [
            text.seconds(number(sound.durationMs / 1000)),
            text.kilobytes(number(sound.bytes / 1024)),
            text.addedBy(scopedAuthor(sound.uploaderAccountId, naming).name),
          ].join(" \u00b7 ");
          const playing = previewing?.key === soundRefKey({ kind: "space", spaceId, soundId: sound.soundId });
          return (
            <li key={sound.soundId} className="space-sounds-row">
              <span className="space-sounds-emoji" aria-hidden="true">{sound.emoji ?? <AudioLines size={18} />}</span>
              <span className="space-sounds-text">
                <b dir="auto" data-user-text="">{sound.name}</b>
                <span>{meta}</span>
              </span>
              <span className="space-sounds-actions">
                <HubIconButton size="sm" label={playing ? text.stopPreview(sound.name) : text.preview(sound.name)}
                  pressed={playing}
                  icon={playing ? <Square size={16} /> : <Headphones size={16} />}
                  onClick={() => void togglePreview(sound, playing)} />
                <HubIconButton size="sm" label={text.edit(sound.name)} icon={<Pencil size={16} />}
                  onClick={() => setEditing(sound)} />
                <HubIconButton size="sm" tone="danger" label={text.remove(sound.name)} icon={<Trash2 size={16} />}
                  onClick={() => void remove(sound)} />
              </span>
            </li>
          );
        })}
      </ul>
    );
  }

  return (
    <div className="space-sounds" data-scope="space-settings" data-part="section-body">
      <div className="space-sounds-head">
        <span className="space-sounds-text">
          <b>{text.count(sounds.length, SPACE_SOUND_PACK_MAX)}</b>
          <span dir="auto">{text.sharedIn(place.name)}</span>
          {full && <span>{text.packFull}</span>}
        </span>
        <HubButton size="sm" variant="secondary" data-sound-action="add" disabled={full || (entry?.status !== "ready" && sounds.length === 0)}
          onClick={() => setEditing("new")}>
          <Plus size={16} aria-hidden="true" />{text.add}
        </HubButton>
      </div>
      <HubSwitch label={text.personalSwitch} description={text.personalSwitchHint} checked={personalAllowed}
        busy={savingPersonal} onCheckedChange={(allowed) => void setPersonal(allowed)} />
      {list}
      {editing !== null && (
        <SoundUploadDialog spaceId={spaceId} sound={editing === "new" ? null : editing}
          onClose={() => setEditing(null)} />
      )}
    </div>
  );
}

/** The section in a dialog: from a group's settings and from the call panel's Manage sounds. */
export function SpaceSoundsDialog({ spaceId, open, onClose }: {
  spaceId: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  return (
    <HubDialog open={open} onClose={onClose} title={messages.spaceAdmin.sectionTitles.sounds}
      closeLabel={messages.common.close} size="md">
      {open && <SpaceSoundsSection spaceId={spaceId} />}
    </HubDialog>
  );
}
