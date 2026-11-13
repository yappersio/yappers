import { describe, expect, it } from "vitest";
import { insertWindow, promoteWindow } from "../model/tree";
import { createWorkspaceDocument, parseWorkspaceDocument } from "./persistence";

describe("Workspace persistence boundary", () => {
  it("round trips exact names, tree, floating positions and promotion restore state", () => {
    const document = createWorkspaceDocument("tr"), id = document.activeWorkspaceId;
    let workspace = document.workspaces[id];
    workspace = insertWindow(workspace, { id: "a", source: { kind: "channel", spaceId: "space", channelId: "channel" } });
    workspace = insertWindow(workspace, { id: "b", source: { kind: "dm", peerId: "elif" } });
    document.workspaces[id] = { ...promoteWindow(workspace, "b"), name: "  İyi Akşamlar 🌙  ", navCollapsed: true };
    expect(parseWorkspaceDocument(JSON.stringify(document))).toEqual(document);
  });
  it("rejects duplicate leaves, invalid ratios, unknown sources and prototype keys atomically", () => {
    const document = createWorkspaceDocument(), workspace = document.workspaces[document.activeWorkspaceId];
    workspace.windows.a = { id: "a", source: { kind: "dm", peerId: "elif" } };
    workspace.root = { id: "split", axis: "x", ratio: .5, a: "a", b: "a" };
    expect(parseWorkspaceDocument(JSON.stringify(document))).toBeNull();
    workspace.root = "a";
    const unknown = JSON.parse(JSON.stringify(document)); unknown.workspaces[workspace.id].windows.a.source.kind = "unknown";
    expect(parseWorkspaceDocument(JSON.stringify(unknown))).toBeNull();
    const polluted = JSON.parse(JSON.stringify(document)); polluted.order[0] = "__proto__";
    expect(parseWorkspaceDocument(JSON.stringify(polluted))).toBeNull();
  });
  it("rejects oversized records without parsing them", () => { expect(parseWorkspaceDocument(" ".repeat(300_000))).toBeNull(); });
  it("rejects duplicate source views even when their window IDs differ", () => {
    const document = createWorkspaceDocument(), key = document.activeWorkspaceId;
    let workspace = insertWindow(document.workspaces[key], { id: "one", source: { kind: "dm", peerId: "elif" } });
    workspace = insertWindow(workspace, { id: "two", source: { kind: "dm", peerId: "elif" } });
    document.workspaces[key] = workspace;
    expect(parseWorkspaceDocument(JSON.stringify(document))).toBeNull();
  });
});
