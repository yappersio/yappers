import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedAcceptSpaceOnboarding,
  scopedSetSpaceOnboarding,
  scopedSpaceOnboarding,
  type ScopedOnboardingDraft,
} from "./scopedOnboardingBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const ROLE_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);

const STATUS = {
  onboarding: {
    operationId: OPERATION_ID,
    enabled: true,
    requiredVersion: 2,
    appliesFromMs: 1_737_000_000_000,
    welcome: "Hello",
    rules: ["Be kind"],
    questions: [
      {
        title: "Pick one",
        multiple: false,
        required: true,
        options: [{ label: "Elf", roleIds: [ROLE_ID] }],
      },
    ],
  },
  pending: true,
  acceptedVersion: null,
  canManage: false,
};

const DRAFT: ScopedOnboardingDraft = {
  enabled: true,
  welcome: "Hello",
  rules: ["Be kind"],
  questions: STATUS.onboarding.questions,
  askEveryoneAgain: false,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedSpaceOnboarding", () => {
  it("parses the status", async () => {
    vi.mocked(invoke).mockResolvedValue(STATUS);
    await expect(scopedSpaceOnboarding(SPACE_ID)).resolves.toEqual(STATUS);
    expect(invoke).toHaveBeenCalledWith("scoped_space_onboarding", { spaceId: SPACE_ID });
  });

  it("accepts a Space with no onboarding", async () => {
    const none = { onboarding: null, pending: false, acceptedVersion: null, canManage: true };
    vi.mocked(invoke).mockResolvedValue(none);
    await expect(scopedSpaceOnboarding(SPACE_ID)).resolves.toEqual(none);
  });

  it("rejects a malformed status and a bad id", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...STATUS, extra: true });
    await expect(scopedSpaceOnboarding(SPACE_ID)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ ...STATUS, pending: "yes" });
    await expect(scopedSpaceOnboarding(SPACE_ID)).rejects.toThrow();
    await expect(scopedSpaceOnboarding("bad")).rejects.toThrow("spaceId is invalid");
  });
});

describe("scopedSetSpaceOnboarding", () => {
  it("passes the draft through", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await expect(scopedSetSpaceOnboarding(SPACE_ID, DRAFT)).resolves.toEqual({
      operationId: OPERATION_ID,
    });
    expect(invoke).toHaveBeenCalledWith("scoped_set_space_onboarding", {
      spaceId: SPACE_ID,
      draft: DRAFT,
    });
  });

  it("refuses a bad role id before invoking", async () => {
    const bad = {
      ...DRAFT,
      questions: [{ ...DRAFT.questions[0], options: [{ label: "Elf", roleIds: ["nope"] }] }],
    };
    await expect(scopedSetSpaceOnboarding(SPACE_ID, bad)).rejects.toThrow("roleId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedAcceptSpaceOnboarding", () => {
  it("sends the shown version and the chosen option indices per question", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedAcceptSpaceOnboarding(SPACE_ID, 2, [[0], []]);
    expect(invoke).toHaveBeenCalledWith("scoped_accept_space_onboarding", {
      spaceId: SPACE_ID,
      acceptedVersion: 2,
      answers: [[0], []],
    });
  });

  it("refuses a bad version or index before invoking", async () => {
    await expect(scopedAcceptSpaceOnboarding(SPACE_ID, -1, [])).rejects.toThrow();
    await expect(scopedAcceptSpaceOnboarding(SPACE_ID, 1, [[-1]])).rejects.toThrow("answer index is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});
