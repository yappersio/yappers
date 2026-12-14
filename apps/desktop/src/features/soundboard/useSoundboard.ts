// The soundboard's hooks: who may use and manage sounds in a call, the shown name of a tile, and
// the actions every surface shares, each raising its own refusal as a toast (the panel, the
// playing chip, the voice settings and the participant menu all change the same values).

import { useMemo } from "react";

import type { SoundboardPeerSetting, SoundRef } from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { useGroups } from "../groups/groupData";
import { useGroupLabel } from "../groups/groupMembers";
import { scopedSpaceCapabilities } from "../scopedSpaces/scopedSpaceCapabilities";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { useLocalAccountId } from "../scopedSpaces/useInviteFlow";
import type { CallScope } from "../calls/callPeopleModel";
import type { SoundboardScope, SoundTile } from "./soundboardModel";
import { personalSoundsAllowed, soundTileState, toggledFavourites } from "./soundboardModel";
import {
  DEFAULT_SOUNDBOARD_SETTINGS,
  fetchPersonalClip,
  fetchSpaceSound,
  playSound,
  previewSound,
  stopPreview,
  setSoundboardFavourites,
  setSoundboardSettings,
  soundboardStore,
  useSoundboardStore,
  type SoundboardFailure,
} from "./soundboardStore";

export type SoundboardText = MessageCatalog["voice"]["soundboard"];

/** The name a tile shows: a Space sound's own, a default sound's from the catalog. */
export function soundTileName(tile: SoundTile, text: SoundboardText): string {
  if (tile.userName !== null) return tile.userName;
  if (tile.defaultKey !== null) return text.default[tile.defaultKey];
  return tile.ref.kind === "space" ? text.otherSpaceSound : text.unknownSound;
}

/** What the local account may do with sounds in the call `scope`, and whether it is a group's. */
export interface SoundboardAccess {
  scope: SoundboardScope;
  group: boolean;
  /** `use_soundboard`; the host checks it again at play time. */
  use: boolean;
  /** `manage_sounds`: the panel links to Space settings > Sounds. */
  manage: boolean;
  /** The call lets the person play their own sounds ("My sounds"); a Space may turn it off. */
  personalAllowed: boolean;
}

export function useSoundboardAccess(callScope: CallScope): SoundboardAccess {
  const accountId = useLocalAccountId();
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const groups = useGroups(accountId);
  const allowedBySpace = useSoundboardStore((state) => state.personalAllowed);
  const spaceId = callScope.kind === "scoped" ? callScope.spaceId : null;
  return useMemo(() => {
    if (spaceId === null) {
      return { scope: { kind: "dm" }, group: false, use: true, manage: false, personalAllowed: true };
    }
    const scope: SoundboardScope = { kind: "space", spaceId };
    const personalAllowed = personalSoundsAllowed(scope, allowedBySpace);
    const space = list?.kind === "spaceList" ? list.spaces.find((summary) => summary.spaceId === spaceId) : undefined;
    if (space !== undefined) {
      return {
        scope,
        group: false,
        use: space.permissions.includes("use_soundboard"),
        manage: scopedSpaceCapabilities(space).manageSounds,
        personalAllowed,
      };
    }
    // A group's summary carries no permission list: its owner and Admins hold every permission;
    // anyone else may try, and the host decides.
    const group = groups.groups.find((candidate) => candidate.groupId === spaceId);
    const admin = group !== undefined && (group.isOwner || group.isAdmin);
    return { scope, group: group !== undefined, use: true, manage: admin, personalAllowed };
  }, [allowedBySpace, groups.groups, list, spaceId]);
}

/**
 * Where a pack's sounds live, as the soundboard names it: the Space's or the group's own name,
 * else "this Space" or "this group". Everyone in that place hears and plays them; there is no
 * personal pack.
 */
export function useSoundPlace(spaceId: string | null): { group: boolean; name: string } {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  const accountId = useLocalAccountId();
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const groups = useGroups(accountId);
  const groupLabel = useGroupLabel();
  return useMemo(() => {
    const space = spaceId === null || list?.kind !== "spaceList" ? undefined
      : list.spaces.find((summary) => summary.spaceId === spaceId);
    if (space !== undefined) return { group: false, name: space.name.trim() || text.thisSpace };
    const group = spaceId === null ? undefined : groups.groups.find((candidate) => candidate.groupId === spaceId);
    if (group !== undefined) return { group: true, name: groupLabel(group) || text.thisGroup };
    return { group: false, name: text.thisSpace };
  }, [groupLabel, groups.groups, list, spaceId, text]);
}

export function failureToast(text: SoundboardText, failure: SoundboardFailure | null): void {
  if (failure === null) return;
  toast.show({
    tone: "danger",
    title: text.errorMessage(failure.code),
    dedupeKey: `soundboard:${failure.code}`,
    owner: "soundboard",
  });
}

export interface SoundboardActions {
  /** Plays a tile for the call; a clip not on this device downloads first. */
  press(tile: SoundTile): void;
  preview(tile: SoundTile): void;
  /** Stops this device's preview. */
  stopPreview(): Promise<void>;
  toggleFavourite(ref: SoundRef): void;
  setMuted(muted: boolean): void;
  setGain(gainPercent: number, commit: boolean): void;
  setPeer(accountId: string, setting: SoundboardPeerSetting, commit: boolean): void;
}

export function useSoundboardActions(): SoundboardActions {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  return useMemo(() => {
    const fail = (failure: SoundboardFailure) => failureToast(text, failure);
    const settings = () => soundboardStore.getState().settings;
    return {
      press(tile) {
        const state = soundboardStore.getState();
        const live = {
          fetching: state.fetching,
          playingKey: state.playing?.key ?? null,
          coolingDown: state.cooldown !== null && state.cooldown.untilMs > Date.now(),
        };
        const shown = soundTileState(tile, live);
        if (shown === "remote" && tile.ref.kind === "space") {
          void fetchSpaceSound(tile.ref.spaceId, tile.ref.soundId).then((failure) => failureToast(text, failure));
          return;
        }
        if (shown === "remote" && tile.ref.kind === "personal") {
          // A library clip from another of the account's devices: fetch it, then play it.
          const ref = tile.ref;
          void fetchPersonalClip(ref).then((failure) => {
            if (failure !== null) {
              failureToast(text, failure);
              return;
            }
            void playSound(ref, tile.durationMs).then((played) => failureToast(text, played));
          });
          return;
        }
        if (shown !== "ready" && shown !== "playing") return;
        void playSound(tile.ref, tile.durationMs).then((failure) => failureToast(text, failure));
      },
      preview(tile) {
        if (!tile.reachable || !tile.shipped) return;
        if (!tile.held && tile.ref.kind === "space") {
          void fetchSpaceSound(tile.ref.spaceId, tile.ref.soundId).then((failure) => failureToast(text, failure));
          return;
        }
        if (!tile.held && tile.ref.kind === "personal") {
          void fetchPersonalClip(tile.ref).then((failure) => failureToast(text, failure));
          return;
        }
        void previewSound(tile.ref).then((failure) => failureToast(text, failure));
      },
      async stopPreview() {
        failureToast(text, await stopPreview());
      },
      toggleFavourite(ref) {
        setSoundboardFavourites(toggledFavourites(soundboardStore.getState().favourites, ref), fail);
      },
      setMuted(muted) {
        setSoundboardSettings({ ...settings(), muted }, true, fail);
        toast.show({
          tone: "info",
          title: muted ? text.mutedToast : text.unmutedToast,
          dedupeKey: "soundboard:mute",
          owner: "soundboard",
        });
      },
      setGain(gainPercent, commit) {
        setSoundboardSettings({ ...settings(), gainPercent }, commit, fail);
      },
      setPeer(accountId, setting, commit) {
        const { [accountId]: _dropped, ...others } = settings().peers;
        const isDefault = !setting.muted && setting.gainPercent === DEFAULT_SOUNDBOARD_SETTINGS.gainPercent;
        const peers = isDefault ? others : { ...others, [accountId]: setting };
        setSoundboardSettings({ ...settings(), peers }, commit, fail);
      },
    };
  }, [text]);
}
