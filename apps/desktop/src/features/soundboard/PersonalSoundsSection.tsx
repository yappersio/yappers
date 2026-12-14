// "My sounds" in Settings > Voice: the account's own library (synced across its devices), each
// sound with its emoji, name, length and size, and Preview, Edit and Remove; Add sound opens the
// upload dialog for the library. A sound added here plays in every Space and call. Removing asks
// first, naming the sound.

import { AudioLines, Download, Headphones, Pencil, Plus, Square, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { PERSONAL_SOUND_LIBRARY_MAX, removePersonalSound, type PersonalSound } from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import { SoundUploadDialog } from "./SoundUploadDialog";
import { soundRefKey } from "./soundboardModel";
import {
  fetchPersonalClip,
  loadPersonalSounds,
  previewSound,
  soundboardFailure,
  soundboardStore,
  stopPreview,
  useSoundboardAccount,
  useSoundboardStore,
} from "./soundboardStore";
import { failureToast } from "./useSoundboard";

export function PersonalSoundsSection() {
  const { messages, localeTag } = useI18n();
  const text = messages.voice.soundboard;
  const confirm = useConfirm();
  const accountId = useLocalAccountId();
  useSoundboardAccount(accountId);
  const library = useSoundboardStore((state) => state.personal);
  const owner = useSoundboardStore((state) => state.accountId);
  const previewing = useSoundboardStore((state) => state.previewing);
  const fetching = useSoundboardStore((state) => state.fetching);
  const [editing, setEditing] = useState<PersonalSound | "new" | null>(null);
  useEffect(() => {
    void loadPersonalSounds();
  }, [accountId]);
  // A preview from this list stops when the section closes.
  useEffect(() => () => {
    if (soundboardStore.getState().previewing !== null) void stopPreview();
  }, []);

  const sounds = library.sounds;
  const full = sounds.length >= PERSONAL_SOUND_LIBRARY_MAX;
  const number = (value: number) => new Intl.NumberFormat(localeTag, { maximumFractionDigits: 1 }).format(value);

  async function togglePreview(sound: PersonalSound, playing: boolean) {
    const ref = { kind: "personal" as const, ownerAccountId: owner, clipHash: sound.clipHash };
    if (playing) {
      failureToast(text, await stopPreview());
      return;
    }
    if (!sound.available) {
      failureToast(text, await fetchPersonalClip(ref));
      return;
    }
    failureToast(text, await previewSound(ref));
  }

  async function remove(sound: PersonalSound) {
    await confirm({
      title: text.removeTitle(sound.name),
      titleWrap: true,
      description: text.personalRemoveDetail,
      confirmLabel: text.removeConfirm,
      tone: "danger",
      target: {
        key: `personal-sound:${sound.clipHash}`,
        isCurrent: () =>
          soundboardStore.getState().personal.sounds.some((candidate) => candidate.clipHash === sound.clipHash),
      },
      action: async () => {
        try {
          await removePersonalSound(sound.clipHash);
        } catch (error) {
          return { ok: false, message: text.errorMessage(soundboardFailure(error).code) };
        }
        toast.show({ tone: "positive", title: text.removed, owner: "soundboard", dedupeKey: "personal-sound-removed" });
        void loadPersonalSounds();
        return { ok: true };
      },
    });
  }

  let list;
  if (sounds.length === 0 && (library.status === "loading" || library.status === "idle")) {
    list = <HubLoading size="panel" label={messages.common.loading} />;
  } else if (sounds.length === 0 && library.status === "error") {
    list = <HubEmptyState size="inline" title={text.loadFailed}
      actions={<HubButton size="sm" variant="secondary" onClick={() => void loadPersonalSounds()}>{text.retry}</HubButton>} />;
  } else if (sounds.length === 0) {
    list = <HubEmptyState size="inline" title={text.emptyPersonal} description={text.emptyPersonalHint} />;
  } else {
    list = (
      <ul className="space-sounds-list" aria-label={text.tabPersonal}>
        {sounds.map((sound) => {
          const key = soundRefKey({ kind: "personal", ownerAccountId: owner, clipHash: sound.clipHash });
          const playing = previewing?.key === key;
          const downloading = fetching.has(key);
          const meta = [text.seconds(number(sound.durationMs / 1000)), text.kilobytes(number(sound.bytes / 1024))]
            .join(" · ");
          return (
            <li key={sound.clipHash} className="space-sounds-row">
              <span className="space-sounds-emoji" aria-hidden="true">{sound.emoji ?? <AudioLines size={18} />}</span>
              <span className="space-sounds-text">
                <b dir="auto" data-user-text="">{sound.name}</b>
                <span>{sound.available ? meta : `${meta} · ${text.notDownloaded}`}</span>
              </span>
              <span className="space-sounds-actions">
                {downloading
                  ? <HubLoading size="inline" label={text.downloading} />
                  : <HubIconButton size="sm" label={playing ? text.stopPreview(sound.name) : text.preview(sound.name)}
                      pressed={playing}
                      icon={playing ? <Square size={16} /> : sound.available ? <Headphones size={16} /> : <Download size={16} />}
                      onClick={() => void togglePreview(sound, playing)} />}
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
    <div className="space-sounds" data-scope="personal-sounds" data-part="section-body">
      <div className="space-sounds-head">
        <span className="space-sounds-text">
          <b>{text.count(sounds.length, PERSONAL_SOUND_LIBRARY_MAX)}</b>
          <span>{text.personalHint}</span>
        </span>
        <HubButton size="sm" variant="secondary" data-sound-action="add-personal"
          disabled={full || library.status !== "ready"} onClick={() => setEditing("new")}>
          <Plus size={16} aria-hidden="true" />{text.add}
        </HubButton>
      </div>
      {list}
      {editing !== null && (
        <SoundUploadDialog target={{ kind: "personal", sound: editing === "new" ? null : editing }}
          onClose={() => setEditing(null)} />
      )}
    </div>
  );
}
