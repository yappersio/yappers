import { describe, expect, it } from "vitest";

import { createDefaultUiLayout } from "../../state/layout/schema";
import { createDockFolder } from "../../state/layout/dockMutations";
import { settleDockFolderRename } from "./dockFolderRenameCompletion";

const attempt = {
  accountId: "account-a",
  folderId: "folder-a",
  label: "Friends",
};

function state(accountId = "account-a", label = "Friends") {
  const document = createDockFolder(
    createDefaultUiLayout(accountId),
    attempt.folderId,
    label,
  );
  return { accountId, hydration: "ready" as const, document };
}

describe("Dock folder rename settlement", () => {
  it.each([
    { status: "committed" } as const,
    { status: "noop", reason: "already_applied" } as const,
  ])("closes only after exact $status state", (result) => {
    expect(settleDockFolderRename(result, state(), attempt)).toBe("completed");
  });

  it("retains retry only for a failed exact-session attempt", () => {
    expect(
      settleDockFolderRename(
        {
          status: "failed",
          error: { code: "ui_layout_write_failed" },
          retryToken: "ui-layout-retry-7",
        },
        state("account-a", "Old name"),
        attempt,
      ),
    ).toBe("retry");
  });

  it("does not offer retry without exact retry ownership", () => {
    expect(
      settleDockFolderRename(
        { status: "failed", error: { code: "ui_layout_write_failed" } },
        state("account-a", "Old name"),
        attempt,
      ),
    ).toBe("invalid-target-or-system");
  });

  it("fails closed for missing, stale, or ABA targets", () => {
    expect(
      settleDockFolderRename(
        { status: "noop", reason: "already_applied" },
        {
          accountId: "account-a",
          hydration: "ready",
          document: createDefaultUiLayout("account-a"),
        },
        attempt,
      ),
    ).toBe("invalid-target-or-system");
    expect(
      settleDockFolderRename(
        { status: "committed" },
        state("account-b"),
        attempt,
      ),
    ).toBe("invalid-target-or-system");
  });
});
