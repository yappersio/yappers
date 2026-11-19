import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, it, vi } from "vitest";

import {
  saveAccountNoticeLanguage,
  saveAccountNoticePolicy,
} from "./accountNoticeBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

it("saves the active account's notice policy", async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  await saveAccountNoticePolicy({
    policy: "none",
    showContent: false,
    mutedUntil: { "dm:other": 42 },
  });
  expect(invoke).toHaveBeenCalledExactlyOnceWith("set_account_notice_policy", {
    policy: {
      policy: "none",
      showContent: false,
      mutedUntil: { "dm:other": 42 },
    },
  });
});

it("saves the active account's notice language, with system as null", async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  await saveAccountNoticeLanguage("tr");
  await saveAccountNoticeLanguage(null);
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["set_account_notice_language", { language: "tr" }],
    ["set_account_notice_language", { language: null }],
  ]);
});

it("keeps a refused save from breaking the settings page", async () => {
  vi.mocked(invoke).mockRejectedValue(new Error("account_switching"));
  await expect(
    saveAccountNoticePolicy({
      policy: "direct",
      showContent: true,
      mutedUntil: {},
    }),
  ).resolves.toBeUndefined();
  await expect(saveAccountNoticeLanguage("en")).resolves.toBeUndefined();
});
