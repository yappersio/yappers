// What a running call tells the person when its audio devices do not run (0.0.1 report,
// 2026-12: a Space call's devices failed, nobody could hear or be heard, and the only way out was
// a small Try again in the voice panel). The notice sits on the call itself, stays while the
// devices do not run, says what is wrong in plain words, and goes once they run again. The
// backend keeps trying them meanwhile (`device_keeper.rs`), which the notice says too.

import type { AudioDeviceState } from "../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../i18n/types";

/** Why the call has no audio, as the person can act on it. */
export type CallAudioProblem =
  | "busy"
  | "not_found"
  | "permission"
  | "format"
  | "unknown"
  | "unsupported"
  | "no_microphone";

/** What the notice offers: open the devices again, pick other ones, or the system's privacy page. */
export type CallAudioAction = "retry" | "devices" | "system_settings";

export interface CallAudioNoticeState {
  problem: CallAudioProblem;
  /** The backend tries the devices again by itself while this shows. */
  retrying: boolean;
  actions: readonly CallAudioAction[];
}

/** The call's audio as its state reports it: a voice channel's or a DM call's. */
export interface CallAudioInput {
  mediaError: string | null;
  deviceState: AudioDeviceState | null;
}

const PROBLEMS: Readonly<Record<string, CallAudioProblem>> = {
  device_busy: "busy",
  device_unavailable: "not_found",
  permission_denied: "permission",
  unsupported_format: "format",
  audio_failed: "unknown",
  unsupported: "unsupported",
};

/**
 * The notice a call's audio needs, or `null` when its devices run (a default standing in for a
 * missing device runs too: a quiet toast says that one). A media error that is not the devices'
 * (another call holds the session, the session ended) is the voice panel's to tell.
 */
export function callAudioNoticeState(
  input: CallAudioInput,
  canOpenSystemSettings: boolean,
): CallAudioNoticeState | null {
  const problem = input.mediaError === null
    ? input.deviceState === "no_microphone" ? "no_microphone" : null
    : PROBLEMS[input.mediaError] ?? null;
  if (problem === null) return null;
  const actions: readonly CallAudioAction[] = problem === "unsupported" ? []
    : problem === "permission" && canOpenSystemSettings ? ["retry", "system_settings"]
      : ["retry", "devices"];
  return { problem, retrying: input.deviceState === "lost", actions };
}

/** What the notice says of `problem`, in the person's words. */
export function callAudioNoticeText(text: MessageCatalog["calls"], problem: CallAudioProblem):
string {
  switch (problem) {
    case "busy": return text.audioDownBusy;
    case "not_found": return text.audioDownNotFound;
    case "permission": return text.audioDownPermission;
    case "format": return text.audioDownFormat;
    case "unknown": return text.audioDownUnknown;
    case "unsupported": return text.audioDownUnsupported;
    case "no_microphone": return text.audioNoMicrophone;
  }
}
