import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createScopedBackend,
  PREVIEW_SLOT,
  type PreviewHost,
} from "../../e2e/preview/index.mjs";
import {
  accountsBindUi,
  accountsList,
  accountsRemove,
  accountsRename,
  accountsSwitch,
} from "../bridge/accountsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const LOCAL = "a".repeat(64);

function install(scenario: "accounts-one" | "accounts-two" | "accounts-five") {
  const host: PreviewHost = {
    emit: () => undefined,
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => "b".repeat(64),
    schedule: () => undefined,
  };
  const backend = createScopedBackend(buildPreviewWorld(scenario), host);
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the preview accounts backend", () => {
  it("binds the page to the world's open slot", async () => {
    install("accounts-two");
    await expect(accountsBindUi()).resolves.toEqual({ slot: PREVIEW_SLOT, sessionId: "1" });
  });

  it("lists one, two and five rows, with the attention, waiting and setup states", async () => {
    install("accounts-one");
    await expect(accountsList()).resolves.toHaveLength(1);
    install("accounts-two");
    await expect(accountsList()).resolves.toHaveLength(2);
    install("accounts-five");
    const rows = await accountsList();
    expect(rows).toHaveLength(5);
    expect(rows.filter((row) => row.active)).toHaveLength(1);
    expect(rows.some((row) => row.state === "attention")).toBe(true);
    expect(rows.some((row) => row.pushWaiting)).toBe(true);
    expect(rows.some((row) => row.state === "setup")).toBe(true);
  });

  it("renames, switches and refuses to remove another open account", async () => {
    install("accounts-five");
    const rows = await accountsList();
    const other = rows.find((row) => !row.active)!;
    await expect(accountsRename(other.slot, "  Side project  ")).resolves.toEqual(
      expect.arrayContaining([expect.objectContaining({ slot: other.slot, label: "Side project" })]),
    );
    await expect(accountsSwitch(other.slot)).resolves.toBeUndefined();
    await expect(accountsRemove(other.slot)).rejects.toMatchObject({
      code: "account_remove_inactive",
    });
  });
});
