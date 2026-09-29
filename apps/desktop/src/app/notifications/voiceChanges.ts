// Who joined or left the voice channel the reader is in (plan slice T5). Pure: the channel's
// participant devices go in with the devices seen before; the counts that joined and left come out,
// with the devices to compare against next time. The reader's own devices and the participants the
// reader blocked (this device plays nothing of them) are not counted: their coming and going is not
// news. `previous` is `null` the first time a channel's participants are read, which only sets the
// baseline -- everyone already there is not "joining".

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";

export interface VoiceChanges {
  joined: number;
  left: number;
  /** The devices now present, without the reader's own and the blocked. */
  devices: ReadonlySet<string>;
}

export function voiceChanges(
  previous: ReadonlySet<string> | null,
  participants: readonly ScopedVoiceParticipant[],
  localAccountId: string,
): VoiceChanges {
  const devices = new Set(
    participants
      .filter((participant) => participant.accountId !== localAccountId && !participant.blocked)
      .map((participant) => participant.deviceId),
  );
  if (previous === null) return { joined: 0, left: 0, devices };
  let joined = 0;
  for (const device of devices) if (!previous.has(device)) joined += 1;
  let left = 0;
  for (const device of previous) if (!devices.has(device)) left += 1;
  return { joined, left, devices };
}
