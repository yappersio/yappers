// The mute and deafen keys (Ctrl+Shift+M and Ctrl+Shift+D, the shell's shortcut registry) work on
// whichever call this device is in: the voice channel it has joined, else the DM call that has
// media. In neither the key is not taken, so it goes on to whatever else wants it.

import { dmCallHasControls } from "../messages/calls/dmCallModel";
import { toggleDmCallFlag } from "../messages/calls/dmCallActions";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { toggleScopedVoiceFlag } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

export type CallFlagControl = "mute" | "deafen";

/** The two kinds of call as the shortcut reaches them; the tests pass fakes. */
export interface CallFlagTargets {
  voiceChannelJoined(): boolean;
  toggleVoiceFlag(control: CallFlagControl): void;
  dmCallHasMedia(): boolean;
  toggleDmCallFlag(control: CallFlagControl): void;
}

const productionTargets: CallFlagTargets = {
  voiceChannelJoined: () => scopedVoiceStore.getState().voice?.channel != null,
  toggleVoiceFlag: (control) =>
    void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, control),
  dmCallHasMedia: () => dmCallHasControls(dmCallStore.getState().state),
  toggleDmCallFlag: (control) => void toggleDmCallFlag(dmCallStore, control),
};

/** Toggles `control` on the call this device is in; `false` (the key is not taken) in none. */
export function toggleActiveCallFlag(
  control: CallFlagControl,
  targets: CallFlagTargets = productionTargets,
): boolean {
  if (targets.voiceChannelJoined()) {
    targets.toggleVoiceFlag(control);
    return true;
  }
  if (targets.dmCallHasMedia()) {
    targets.toggleDmCallFlag(control);
    return true;
  }
  return false;
}
