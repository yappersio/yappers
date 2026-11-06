// The voice rooms the open canvas shows in a visible window (0.0.1 test #30). The call strip
// steps aside while its call's own window is on screen (one-home rule), so the canvas publishes
// the rooms of its visible voice windows while it is mounted.

import { useEffect, useSyncExternalStore } from "react";

import type { WorkspaceSource } from "../model/types";

let published: ReadonlySet<string> = new Set();
const listeners = new Set<() => void>();

const roomKey = (spaceId: string, channelId: string) => `${spaceId}\n${channelId}`;

function publish(next: ReadonlySet<string>) {
  published = next;
  for (const listener of listeners) listener();
}

/** Publishes the voice rooms among `sources` (the canvas's visible windows) while mounted. */
export function usePublishVisibleVoiceWindows(sources: readonly WorkspaceSource[]): void {
  const key = sources.flatMap((source) => source.kind === "voice"
    ? [roomKey(source.spaceId, source.channelId)] : []).sort().join("\0");
  useEffect(() => {
    if (key === "") return undefined;
    const rooms = new Set(key.split("\0"));
    publish(rooms);
    return () => {
      if (published === rooms) publish(new Set());
    };
  }, [key]);
}

/** Whether a visible canvas window shows the voice room `spaceId`/`channelId`. */
export function useVoiceWindowVisible(room: { spaceId: string; channelId: string } | null): boolean {
  const rooms = useSyncExternalStore((listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }, () => published, () => published);
  return room !== null && rooms.has(roomKey(room.spaceId, room.channelId));
}
