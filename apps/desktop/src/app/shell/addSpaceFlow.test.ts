import { describe, expect, it, vi } from "vitest";

import {
  addSpaceDialogDismisses,
  addSpaceDockItems,
  opensAddSpaceDialog,
  runAddSpaceChoice,
} from "./addSpaceFlow";

describe("the dock add tile", () => {
  it("is one slot beside Spaces and keeps New and Join whole in an empty dock", () => {
    const items = [{ kind: "space" }, { kind: "create" }, { kind: "join" }];
    expect(addSpaceDockItems(items, true).map((item) => item.kind)).toEqual(["space", "create"]);
    expect(addSpaceDockItems(items, false).map((item) => item.kind)).toEqual(["space", "create", "join"]);
  });

  it("opens the Add a Space dialog from the one tile, not a direct flow", () => {
    expect(opensAddSpaceDialog("create", true)).toBe(true);
    expect(opensAddSpaceDialog("join", true)).toBe(true);
    expect(opensAddSpaceDialog("space", true)).toBe(false);
    expect(opensAddSpaceDialog("create", false)).toBe(false);
    expect(opensAddSpaceDialog("join", false)).toBe(false);
  });
});

describe("the Add a Space dialog", () => {
  it("sends New Space to create and Join a Space to join", () => {
    const handlers = { create: vi.fn(), join: vi.fn() };
    runAddSpaceChoice("create", handlers);
    expect(handlers.create).toHaveBeenCalledTimes(1);
    expect(handlers.join).not.toHaveBeenCalled();
    runAddSpaceChoice("join", handlers);
    expect(handlers.join).toHaveBeenCalledTimes(1);
    expect(handlers.create).toHaveBeenCalledTimes(1);
  });

  it("closes on Escape and leaves every other key alone", () => {
    expect(addSpaceDialogDismisses("Escape")).toBe(true);
    expect(addSpaceDialogDismisses("Enter")).toBe(false);
    expect(addSpaceDialogDismisses(" ")).toBe(false);
  });
});
