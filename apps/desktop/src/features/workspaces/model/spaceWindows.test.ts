import { describe, expect, it } from "vitest";
import { createWorkspaceStore } from "../state/workspaceStore";
import { createWorkspaceDocument, parseWorkspaceDocument } from "../state/persistence";
import { leaves } from "./tree";
import { shownSource, sourceKey } from "./types";

function memory() { const values = new Map<string, string>(); return { values, getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } }; }
const sources = (store: ReturnType<typeof createWorkspaceStore>) => Object.values(store.active().windows).map(window => window.source);

describe("Space windows on the Canvas", () => {
  it("gathers the Space's open rooms into the Space window, in the focused room's place", () => {
    const store = createWorkspaceStore(() => memory()); store.hydrate("alice");
    const general = store.addWindow({ kind: "channel", spaceId: "tokyo", channelId: "general" })!;
    store.addWindow({ kind: "dm", peerId: "elif" });
    const lounge = store.addWindow({ kind: "voice", spaceId: "tokyo", channelId: "lounge" })!;
    store.addWindow({ kind: "files", source: { kind: "channel", spaceId: "tokyo", channelId: "general" } });
    store.addWindow({ kind: "channel", spaceId: "film", channelId: "general" });
    store.updateWorkspace(store.active().id, current => ({ ...current, focusedId: lounge }));
    const space = store.addWindow({ kind: "space", spaceId: "tokyo" }, { title: "Tokyo Crew" });
    expect(space).toBe(lounge);
    const workspace = store.active();
    expect(workspace.windows[lounge]).toEqual({ id: lounge, source: { kind: "space", spaceId: "tokyo", room: { kind: "voice", channelId: "lounge" } }, title: "Tokyo Crew" });
    expect(workspace.windows[general]).toBeUndefined();
    expect(leaves(workspace.root)).not.toContain(general);
    expect(workspace.focusedId).toBe(lounge);
    // Another Space's room, a DM and the room's Files stay windows of their own.
    expect(sources(store).map(sourceKey).sort()).toEqual(["channel:film:general", "dm:elif", "files:channel:tokyo:general", "space:tokyo"]);
  });

  it("shows a room of a Space the canvas holds whole in that Space's window", () => {
    const store = createWorkspaceStore(() => memory()); store.hydrate("alice");
    const space = store.addWindow({ kind: "space", spaceId: "tokyo" })!;
    expect(store.active().windows[space].source).toEqual({ kind: "space", spaceId: "tokyo" });
    expect(store.addWindow({ kind: "channel", spaceId: "tokyo", channelId: "food" })).toBe(space);
    expect(Object.keys(store.active().windows)).toEqual([space]);
    expect(shownSource(store.active().windows[space].source)).toEqual({ kind: "channel", spaceId: "tokyo", channelId: "food" });
    expect(store.showSpaceRoom(space, { kind: "voice", channelId: "lounge" })).toBe(true);
    expect(shownSource(store.active().windows[space].source)).toEqual({ kind: "voice", spaceId: "tokyo", channelId: "lounge" });
    // A stage or a share of that Space is not a room of the tree: it opens beside it.
    expect(store.addWindow({ kind: "stage", spaceId: "tokyo", channelId: "lounge" })).not.toBe(space);
  });

  it("keeps the chosen room across a reload, and an older canvas opens exactly as it was saved", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const space = store.addWindow({ kind: "space", spaceId: "tokyo" })!;
    store.showSpaceRoom(space, { kind: "channel", channelId: "general" });
    const restored = createWorkspaceStore(() => storage); restored.hydrate("alice");
    expect(restored.active()).toEqual(store.active());

    const older = createWorkspaceDocument();
    older.workspaces[older.activeWorkspaceId] = { ...older.workspaces[older.activeWorkspaceId], root: "a", focusedId: "a",
      windows: { a: { id: "a", source: { kind: "channel", spaceId: "tokyo", channelId: "general" }, title: "general" } } };
    expect(parseWorkspaceDocument(JSON.stringify(older))).toEqual(older);
  });

  it("refuses a Space window whose room is malformed", () => {
    const document = createWorkspaceDocument(), workspace = document.workspaces[document.activeWorkspaceId];
    workspace.root = "a";
    workspace.windows.a = { id: "a", source: { kind: "space", spaceId: "tokyo", room: { kind: "channel", channelId: "general" } } };
    expect(parseWorkspaceDocument(JSON.stringify(document))).toEqual(document);
    const bad = JSON.parse(JSON.stringify(document)); bad.workspaces[workspace.id].windows.a.source.room = { kind: "stage", channelId: "general" };
    expect(parseWorkspaceDocument(JSON.stringify(bad))).toBeNull();
  });
});
