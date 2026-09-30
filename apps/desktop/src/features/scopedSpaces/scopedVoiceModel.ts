// Pure view-model helpers for Space voice (plan slice V9): who speaks in
// which channel, what a participant's voice link says to the user, and the
// mute and deafen flags a panel button asks for. No React, store or bridge
// calls -- plain functions over what the voice bridge already returned.

import type {
  ScopedVoiceLink,
  ScopedVoiceParticipant,
  ScopedVoiceSpeakers,
} from "../../bridge/scopedVoiceBridge";

/** One participant device's identity, as the speaking set and participant rows share it. */
export function scopedVoiceDeviceKey(accountId: string, deviceId: string): string {
  return `${accountId}:${deviceId}`;
}

const NOBODY_SPEAKS: ReadonlySet<string> = new Set();

/** The devices speaking in `channelId` of `spaceId` now; the speaking set only ever covers this device's own channel, so any other channel has nobody. */
export function scopedVoiceSpeakingKeys(
  speakers: ScopedVoiceSpeakers,
  spaceId: string,
  channelId: string,
): ReadonlySet<string> {
  if (speakers.spaceId !== spaceId || speakers.channelId !== channelId) return NOBODY_SPEAKS;
  if (speakers.speakers.length === 0) return NOBODY_SPEAKS;
  return new Set(
    speakers.speakers.map((speaker) => scopedVoiceDeviceKey(speaker.accountId, speaker.deviceId)),
  );
}

/** Whether the device `key` speaks in `channelId` of `spaceId` now (one device, without a set). */
export function scopedVoiceSpeaksIn(
  speakers: ScopedVoiceSpeakers,
  spaceId: string,
  channelId: string,
  key: string,
): boolean {
  if (speakers.spaceId !== spaceId || speakers.channelId !== channelId) return false;
  return speakers.speakers.some(
    (speaker) => scopedVoiceDeviceKey(speaker.accountId, speaker.deviceId) === key,
  );
}

/**
 * What a participant row says about this device's voice link to it:
 * `relayed` while it runs through a relay rather than directly -- the one
 * warning, since audio may lag -- `connecting` while it dials or awaits the
 * peer and `reconnecting` while it retries for any reason, both shown
 * without alarm, and `null` for a direct or unknown path and for a row with
 * no link (this device itself, or a channel this device has no media in).
 */
export type ScopedVoiceLinkNotice = "relayed" | "connecting" | "reconnecting";

export function scopedVoiceLinkNotice(link: ScopedVoiceLink | null): ScopedVoiceLinkNotice | null {
  if (link === null) return null;
  switch (link.state) {
    case "dialing":
    case "awaiting_peer":
      return "connecting";
    case "retrying":
      return "reconnecting";
    case "connected":
      return link.path === "relayed" ? "relayed" : null;
  }
}

export interface ScopedVoiceFlags {
  muted: boolean;
  deafened: boolean;
}

/**
 * The flags a mute or deafen button asks for, as Discord's own controls
 * behave: deafening also mutes; undeafening restores the mute the device had
 * before it deafened (`mutedBeforeDeafen`); and unmuting while deafened
 * undeafens too, since a deafened device is always muted.
 */
export function scopedVoiceToggledFlags(
  control: "mute" | "deafen",
  current: ScopedVoiceFlags,
  mutedBeforeDeafen: boolean,
): ScopedVoiceFlags {
  if (control === "deafen") {
    return current.deafened
      ? { muted: mutedBeforeDeafen, deafened: false }
      : { muted: true, deafened: true };
  }
  if (current.deafened) return { muted: false, deafened: false };
  return { muted: !current.muted, deafened: false };
}

/** Participants in a stable reading order: this device first, then by how long each has taken part. */
export function orderedScopedVoiceParticipants(
  participants: readonly ScopedVoiceParticipant[],
): ScopedVoiceParticipant[] {
  return [...participants].sort((left, right) => {
    if (left.isLocal !== right.isLocal) return left.isLocal ? -1 : 1;
    return left.sinceMs - right.sinceMs;
  });
}
