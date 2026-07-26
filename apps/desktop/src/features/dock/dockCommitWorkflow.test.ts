import { describe, expect, it, vi } from "vitest";

import type { UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";
import { createDockFolderAndMove } from "./dockCommitWorkflow";

const nonCommittedResults = [
  { status: "noop", reason: "already_applied" },
  { status: "unavailable", reason: "not_ready" },
  { status: "unavailable", reason: "superseded" },
  {
    status: "failed",
    error: { code: "ui_layout_write_failed" },
  },
] satisfies UiLayoutCommitResult[];

describe("createDockFolderAndMove", () => {
  it.each(nonCommittedResults)(
    "does not move when folder creation resolves $status",
    async (result) => {
      const createFolder = vi.fn(async () => result);
      const moveToFolder = vi.fn(async () => ({
        status: "committed",
      }) satisfies UiLayoutCommitResult);

      await expect(
        createDockFolderAndMove(createFolder, moveToFolder),
      ).resolves.toEqual(result);
      expect(createFolder).toHaveBeenCalledOnce();
      expect(moveToFolder).not.toHaveBeenCalled();
    },
  );

  it("moves only after durable folder creation and returns move outcome", async () => {
    const order: string[] = [];
    const createFolder = vi.fn(async () => {
      order.push("create");
      return { status: "committed" } satisfies UiLayoutCommitResult;
    });
    const moveResult = {
      status: "failed",
      error: { code: "ui_layout_write_failed" },
    } satisfies UiLayoutCommitResult;
    const moveToFolder = vi.fn(async () => {
      order.push("move");
      return moveResult;
    });

    await expect(
      createDockFolderAndMove(createFolder, moveToFolder),
    ).resolves.toEqual(moveResult);
    expect(order).toEqual(["create", "move"]);
  });
});
