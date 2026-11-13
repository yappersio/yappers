// What right-clicking a voice participant offers (test round 1, T12), pure:
// the person's profile where the app can show one, a volume slider (`0..=200`
// percent of their own level, kept on this device only), Mute for me, and
// below them the person actions every Space member menu has (Message, Add
// friend, Block, ...). The menu is built from what the participant's row
// already knows; `ScopedVoiceParticipantMenu.tsx` supplies the stores and the
// actions.

import { UserRound, Volume2, VolumeX } from "lucide-react";

import { MAX_VOICE_PEER_GAIN_PERCENT } from "../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";

import { VOLUME_STEP_PERCENT, type PeerVolume } from "./scopedVoicePeerVolumes";

type VoiceText = MessageCatalog["voice"];

export interface VoiceParticipantMenuInput {
  text: VoiceText;
  volume: PeerVolume;
  /** The error code of the last volume change that did not hold, shown under the slider. */
  failureCode: string | null;
  /** The person actions below the volume: Message, Add friend, Block, ...; none outside a Space. */
  relationItems: readonly HubMenuEntry[];
  /** The person's link in words ("Direct · 37 ms"), the menu's first line; none without a link. */
  detail?: string | null;
  /** Opens the person's profile; omitted when the app cannot show one. */
  onOpenProfile?: (() => void) | null;
  onVolumeChange(gainPercent: number): void;
  onVolumeCommit(gainPercent: number): void;
  onToggleMute(): void;
}

/** The words under the volume slider when its last change did not hold. */
export function volumeFailureText(code: string, text: VoiceText): string {
  return code === "scoped_storage_unavailable" ? text.volumeNotKept : text.volumeRefused;
}

export function voiceParticipantMenuEntries(input: VoiceParticipantMenuInput): HubMenuEntry[] {
  const { text, volume, failureCode, relationItems, detail } = input;
  const profile: HubMenuEntry[] =
    input.onOpenProfile == null
      ? []
      : [
          {
            id: "profile",
            label: text.viewProfile,
            icon: <UserRound aria-hidden="true" size={15} />,
            onSelect: input.onOpenProfile,
          },
        ];
  const own: HubMenuEntry[] = [
    ...profile,
    {
      kind: "slider",
      id: "volume",
      label: text.participantVolume,
      value: volume.gainPercent,
      min: 0,
      max: MAX_VOICE_PEER_GAIN_PERCENT,
      step: VOLUME_STEP_PERCENT,
      format: text.participantVolumeValue,
      description: failureCode === null ? undefined : volumeFailureText(failureCode, text),
      onValueChange: input.onVolumeChange,
      onValueCommit: input.onVolumeCommit,
    },
    {
      id: "mute",
      label: volume.muted ? text.unmuteForMe : text.muteForMe,
      icon: volume.muted ? (
        <Volume2 aria-hidden="true" size={15} />
      ) : (
        <VolumeX aria-hidden="true" size={15} />
      ),
      onSelect: input.onToggleMute,
    },
  ];
  // The link's words head the menu: the tile's mark shows them only to a pointer.
  const entries: HubMenuEntry[] = detail
    ? [{ kind: "group", id: "link", label: detail, items: own }] : own;
  if (relationItems.length > 0) {
    entries.push({ kind: "separator", id: "person" }, ...relationItems);
  }
  return entries;
}
