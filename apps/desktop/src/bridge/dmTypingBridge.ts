import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const DM_TYPING_CHANGED_EVENT = "dm-typing-changed";
export interface DmTypingResponse {
  accountId: string;
  sessionId: string;
  networkGeneration: string;
  outcome: "written" | "coalesced" | "no_live_connection";
}
export interface DmTypingChanged {
  accountId: string | null;
  sessionId: string;
  networkGeneration: string;
  typingGeneration: string | null;
  peerAccountId: string | null;
  active: boolean;
  reset: boolean;
}
/** Live-only; a missing connection never queues or dials. */
export function sendDmTyping(peerAccountId: string, active: boolean): Promise<DmTypingResponse> {
  return invoke<DmTypingResponse>("send_dm_typing", { peerAccountId, active });
}
/** Screens must discard stale account/session/network bindings and clear on reset. */
export function listenForDmTyping(onChanged: (event: DmTypingChanged) => void): Promise<UnlistenFn> {
  return listen<DmTypingChanged>(DM_TYPING_CHANGED_EVENT, (event) => onChanged(event.payload));
}
