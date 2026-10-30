// Onboarding with and without an app password (test round 1, T30): the two account commands take
// the password only when one was chosen, so an account made without one is created exactly as it
// always was.

import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { createAccount, importAccount } from "./backend";
import { snapshotFixture } from "./boundaryValidation.fixtures";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (command) => command === "create_account"
      ? { snapshot: snapshotFixture, verificationPositions: [0, 1, 2], backupWords: "test words" }
      : snapshotFixture);
});

describe("creating an account", () => {
  it("sends no password when none was chosen (the step skipped)", async () => {
    await createAccount();
    expect(invoke).toHaveBeenLastCalledWith("create_account");
    await createAccount(undefined);
    expect(invoke).toHaveBeenLastCalledWith("create_account");
  });

  it("seals the new device's keys with the password chosen", async () => {
    await createAccount("correct horse");
    expect(invoke).toHaveBeenLastCalledWith("create_account", { password: "correct horse" });
  });
});

describe("importing an account", () => {
  it("sends the words alone when no password was chosen", async () => {
    await importAccount("one two three");
    expect(invoke).toHaveBeenLastCalledWith("import_account", { words: "one two three" });
  });

  it("sends the password beside the words when one was chosen", async () => {
    await importAccount("one two three", "correct horse");
    expect(invoke).toHaveBeenLastCalledWith("import_account", {
      words: "one two three",
      password: "correct horse",
    });
  });
});
