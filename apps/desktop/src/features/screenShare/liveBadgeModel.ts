// What a LIVE badge does (T13, SS5; `docs/design/screen-share.md`, "Watching"): one word for each
// state a sharer's badge can be in, from the watch controller's state and the facts about the
// sharer. Pure.
//
//   - `static`: it only says the person is live -- this device's own share, or someone the reader
//     blocked (their stream is not shown, as their audio is not played).
//   - `watch`: one click watches.
//   - `pending`: the watch is being set up; another click is nothing.
//   - `watching`: this device watches this sharer now.

import type { StreamPeer } from "../../bridge/screenShareBridge";

import { samePeer, type WatchState } from "./watchController";

export type LiveBadgeMode = "static" | "watch" | "pending" | "watching";

export function liveBadgeMode(
  watch: Pick<WatchState, "phase" | "sharer">,
  peer: StreamPeer,
  facts: { own: boolean; blocked: boolean },
): LiveBadgeMode {
  if (facts.own || facts.blocked) return "static";
  if (watch.sharer === null || !samePeer(watch.sharer, peer)) return "watch";
  switch (watch.phase) {
    case "starting":
      return "pending";
    case "watching":
      return "watching";
    case "idle":
      return "watch";
  }
}
