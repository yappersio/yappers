import { describe, expect, it } from "vitest";

import { createDefaultUiLayout, parseUiLayoutDocument } from "./schema";

const ACCOUNT = "a".repeat(64);

describe("batch folder/canvas storage format boundaries", () => {
  it("the current reader rejects unknown root and dock sync keys", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    expect(parseUiLayoutDocument(current, ACCOUNT)).not.toBeNull();
    expect(parseUiLayoutDocument({ ...current, syncedDock: {} }, ACCOUNT)).toBeNull();
    expect(parseUiLayoutDocument({ ...current, dock: { ...current.dock, syncedFolders: {} } }, ACCOUNT))
      .toBeNull();
  });

  it("the current folder reader rejects an added icon or photo field", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    const folder = { label: "Friends", children: [] };
    const dock = { ...current.dock, order: [{ kind: "folder", folderId: "folder-1" }],
      folders: { "folder-1": folder } };
    expect(parseUiLayoutDocument({ ...current, dock }, ACCOUNT)).not.toBeNull();
    for (const visual of [{ icon: "users" }, { photo: "managed-photo" }]) {
      expect(parseUiLayoutDocument({ ...current, dock: { ...dock,
        folders: { "folder-1": { ...folder, ...visual } } } }, ACCOUNT)).toBeNull();
    }
  });

  it("the current dock reader rejects a stored canvas reference", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    expect(parseUiLayoutDocument({ ...current,
      dock: { ...current.dock, order: [{ kind: "canvas", canvasId: "canvas-1" }] } }, ACCOUNT))
      .toBeNull();
  });

  it("the current canvas reader rejects a Space-channel pane source", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    const panel = { kind: "private-conversation", source: { type: "contact", accountId: "peer-1" },
      appearanceOverrides: {} };
    const canvas = { name: "Work", focusedPanelId: "panel-1", appearance: current.messages.defaults.appearance,
      root: { type: "panel", instanceId: "panel-1" }, panels: { "panel-1": panel } };
    const messages = { ...current.messages, canvasOrder: ["canvas-1"], canvases: { "canvas-1": canvas } };
    expect(parseUiLayoutDocument({ ...current, messages }, ACCOUNT)).not.toBeNull();
    expect(parseUiLayoutDocument({ ...current, messages: { ...messages,
      canvases: { "canvas-1": { ...canvas, panels: { "panel-1": { ...panel,
        source: { type: "space-channel", spaceId: "space-1", channelId: "channel-1" } } } } } } }, ACCOUNT))
      .toBeNull();
  });
});
