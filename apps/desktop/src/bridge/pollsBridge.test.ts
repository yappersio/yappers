import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { parseScopedPoll, parseScopedMessage } from "./scopedMessageDto";
import {
  scopedCreatePoll,
  scopedEndPoll,
  scopedPollVoters,
  scopedSetPollVote,
} from "./scopedMessagesBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const MESSAGE_ID = "1".repeat(64);
const OPERATION_ID = "2".repeat(64);
const ACCOUNT_ID = "3".repeat(64);
const DEVICE_ID = "4".repeat(64);

function poll(overrides: Record<string, unknown> = {}) {
  return {
    question: "Lunch?",
    options: [
      { text: "Pizza", count: 2, chosen: true },
      { text: "Sushi", count: 0, chosen: false },
    ],
    multiple: false,
    showVoters: true,
    endsAtMs: null,
    endedAtMs: null,
    totalVotes: 2,
    myChoices: 1,
    canVote: true,
    canEnd: false,
    ...overrides,
  };
}

function message(pollValue: unknown) {
  return {
    messageId: MESSAGE_ID,
    createOperationId: OPERATION_ID,
    authorAccountId: ACCOUNT_ID,
    authorDeviceId: DEVICE_ID,
    createdAtMs: 1_737_000_000_000,
    edited: false,
    content: {
      kind: "available",
      text: "Poll: Lunch? (update to vote)",
      attachments: [],
      gif: null,
      gifInvalid: false,
      sticker: null,
    },
    delivery: null,
    reactions: [],
    poll: pollValue,
    pinned: false,
    blockedAuthor: false,
    newcomer: false,
    roleMention: false,
    replyTo: null,
    review: null,
  };
}

describe("poll DTO parsing", () => {
  it("accepts a poll card on a scoped message", () => {
    const parsed = parseScopedMessage(message(poll()));
    expect(parsed.poll?.question).toBe("Lunch?");
    expect(parsed.poll?.options.map((option) => option.count)).toEqual([2, 0]);
    expect(parsed.poll?.myChoices).toBe(1);
  });

  it("rejects a chosen flag that disagrees with myChoices", () => {
    expect(() =>
      parseScopedMessage(
        message(
          poll({
            options: [
              { text: "Pizza", count: 2, chosen: false },
              { text: "Sushi", count: 0, chosen: false },
            ],
          }),
        ),
      ),
    ).toThrow();
  });

  it("rejects duplicate options and an eleventh option", () => {
    expect(() =>
      parseScopedPoll(
        poll({
          options: [
            { text: "Same", count: 0, chosen: false },
            { text: "Same", count: 0, chosen: false },
          ],
        }),
      ),
    ).toThrow();
    const eleven = Array.from({ length: 11 }, (_, index) => ({
      text: `Option ${index}`,
      count: 0,
      chosen: false,
    }));
    expect(() => parseScopedPoll(poll({ options: eleven, myChoices: 0 }))).toThrow();
  });

  it("rejects a non-boolean flag and a choice bit past the options", () => {
    expect(() => parseScopedPoll(poll({ canVote: "yes" }))).toThrow();
    expect(() => parseScopedPoll(poll({ myChoices: 1 << 10 }))).toThrow();
  });
});

describe("poll command wrappers", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("sends the create command with its exact arguments", async () => {
    vi.mocked(invoke).mockResolvedValue({
      messageId: MESSAGE_ID,
      operationId: OPERATION_ID,
    });
    await scopedCreatePoll(
      "a".repeat(64),
      "b".repeat(64),
      "Lunch?",
      ["Pizza", "Sushi"],
      true,
      false,
      1_700_000_000_000,
    );
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_poll", {
      spaceId: "a".repeat(64),
      channelId: "b".repeat(64),
      question: "Lunch?",
      options: ["Pizza", "Sushi"],
      multiple: true,
      showVoters: false,
      endsAtMs: 1_700_000_000_000,
    });
  });

  it("rejects two identical options before invoking", async () => {
    await expect(
      scopedCreatePoll("a".repeat(64), "b".repeat(64), "Q", ["same", "same"], false, true, null),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("sends the vote and end commands with the poll choices", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedSetPollVote("a".repeat(64), "b".repeat(64), MESSAGE_ID, 5);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_poll_vote", {
      spaceId: "a".repeat(64),
      channelId: "b".repeat(64),
      messageId: MESSAGE_ID,
      choices: 5,
    });
    await scopedEndPoll("a".repeat(64), "b".repeat(64), MESSAGE_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_end_poll", {
      spaceId: "a".repeat(64),
      channelId: "b".repeat(64),
      messageId: MESSAGE_ID,
    });
  });

  it("pages poll voters by option", async () => {
    vi.mocked(invoke).mockResolvedValue({ accountIds: [ACCOUNT_ID], next: null });
    const page = await scopedPollVoters(
      "a".repeat(64),
      "b".repeat(64),
      MESSAGE_ID,
      1,
      null,
      50,
    );
    expect(page.accountIds).toEqual([ACCOUNT_ID]);
    expect(invoke).toHaveBeenLastCalledWith("scoped_poll_voters", {
      spaceId: "a".repeat(64),
      channelId: "b".repeat(64),
      messageId: MESSAGE_ID,
      option: 1,
      cursor: null,
      limit: 50,
    });
  });
});
