// A Space window holds its Space's rooms: a room of that Space opened on the same canvas shows
// in the Space window instead of a window of its own, and a Space window added to a canvas that
// already shows some of its rooms takes them in. Only rooms group (a text channel, a voice room);
// a room's Pins, Files, stage or a screen share stay windows of their own.

import { removeWindow } from "./tree";
import type { SpaceRoom, Workspace, WorkspaceSource } from "./types";

/** The Space and room `source` shows, when it is a room a Space window can show. */
export function spaceRoomOf(source: WorkspaceSource): { spaceId: string; room: SpaceRoom } | null {
  return source.kind === "channel" || source.kind === "voice"
    ? { spaceId: source.spaceId, room: { kind: source.kind, channelId: source.channelId } }
    : null;
}

/** The canvas's window of the whole Space `spaceId`, if it has one. */
export function spaceWindowId(workspace: Workspace, spaceId: string): string | null {
  return Object.values(workspace.windows).find(window => window.source.kind === "space" && window.source.spaceId === spaceId)?.id ?? null;
}

/** Space window `windowId` shows `room`; unchanged when it already does. */
export function showSpaceRoom(workspace: Workspace, windowId: string, room: SpaceRoom): Workspace {
  const window = workspace.windows[windowId];
  if (window?.source.kind !== "space") return workspace;
  const current = window.source.room;
  if (current?.kind === room.kind && current.channelId === room.channelId) return workspace;
  return { ...workspace, focusedId: windowId, windows: { ...workspace.windows, [windowId]: { ...window, source: { ...window.source, room } } } };
}

/**
 * Takes the canvas's windows of `source`'s rooms into one Space window: the focused one (else the
 * first) becomes the Space window in its own place, showing its room, and the others close. `null`
 * when the canvas shows none of the Space's rooms.
 */
export function gatherSpaceRooms(workspace: Workspace, source: Extract<WorkspaceSource, { kind: "space" }>, title?: string): { workspace: Workspace; windowId: string } | null {
  const rooms = Object.values(workspace.windows).filter(window => spaceRoomOf(window.source)?.spaceId === source.spaceId);
  if (rooms.length === 0) return null;
  const host = rooms.find(window => window.id === workspace.focusedId) ?? rooms[0];
  const room = source.room ?? spaceRoomOf(host.source)!.room;
  let next: Workspace = { ...workspace, focusedId: host.id, windows: { ...workspace.windows,
    [host.id]: { id: host.id, source: { kind: "space", spaceId: source.spaceId, room }, ...(title === undefined ? {} : { title }) } } };
  for (const other of rooms) if (other.id !== host.id) next = removeWindow(next, other.id);
  return { workspace: { ...next, focusedId: host.id }, windowId: host.id };
}
