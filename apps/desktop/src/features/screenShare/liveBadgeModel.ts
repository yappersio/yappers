// What a LIVE badge does (M6; design 4.12): one word for each state a sharer's screen badge can
// be in, from the subscription registry's entry and the facts about the sharer. Pure.
//
//   - `static`: it only says the person is live -- this device's own share, or someone the reader
//     blocked (their stream is not shown, as their audio is not played).
//   - `watch`: one click watches (a Space screen that waits for Watch, or another screen past the
//     one watched).
//   - `pending`: the watch is being set up; another click is nothing.
//   - `watching`: this device watches this sharer now.

import type { StreamPeer } from "../../bridge/screenShareBridge";

import { mediaKey, samePeer, type MediaEntryState } from "./watchController";

export type LiveBadgeMode = "static" | "watch" | "pending" | "watching";

export function liveBadgeMode(
  entry: Pick<MediaEntryState, "phase" | "peer" | "key">,
  peer: StreamPeer,
  facts: { own: boolean; blocked: boolean },
): LiveBadgeMode {
  if (facts.own || facts.blocked) return "static";
  if (entry.peer === null || !samePeer(entry.peer, peer)) return "watch";
  switch (entry.phase) {
    case "starting":
      return "pending";
    case "watching":
      return "watching";
    case "idle":
      return "watch";
  }
}

/** The media key of a peer's screen badge. */
export function screenBadgeKey(peer: StreamPeer): string {
  return mediaKey(peer, "screen");
}
