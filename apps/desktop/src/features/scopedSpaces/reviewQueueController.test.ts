import { describe, expect, it, vi } from "vitest";

import type { ScopedHeldMessage } from "../../bridge/scopedWordFilterBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import type { ToastOptions } from "../../shared/ui/overlay/toastQueue";
import {
  createReviewQueue,
  type ReviewQueue,
  type ReviewQueueDeps,
} from "./reviewQueueController";

const CHANNEL = "c".repeat(64);
const AUTHOR = "a".repeat(64);

function held(key: string, overrides: Partial<ScopedHeldMessage["message"]> = {}): ScopedHeldMessage {
  return {
    channelId: CHANNEL,
    message: {
      messageId: key.repeat(64).slice(0, 64),
      createOperationId: key.repeat(64).slice(0, 64),
      authorAccountId: AUTHOR,
      authorDeviceId: "d".repeat(64),
      createdAtMs: 1_000,
      edited: false,
      content: { kind: "available", text: `held ${key}`, attachments: [] },
      delivery: null,
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
      review: { revisionOperationId: "r".repeat(64), entries: ["casino"], reasons: [], expiresAtMs: 9_000_000 },
      ...overrides,
    },
  };
}

const ONE = held("1");
const TWO = held("2");

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function setup(overrides: Partial<ReviewQueueDeps> = {}, answer: ConfirmResult<unknown>["status"] = "confirmed") {
  const toasts: ToastOptions[] = [];
  const questions: ConfirmRequest<unknown>[] = [];
  const deps: ReviewQueueDeps = {
    list: vi.fn(async () => [ONE, TWO]),
    approve: vi.fn(async () => ({ ok: true as const })),
    remove: vi.fn(async () => ({ ok: true as const })),
    confirm: (async (request: ConfirmRequest<unknown>): Promise<ConfirmResult<unknown>> => {
      questions.push(request);
      if (request.target !== undefined && !request.target.isCurrent()) return { status: "invalidated" };
      return { status: answer };
    }) as ReviewQueueDeps["confirm"],
    notify: (options) => void toasts.push(options),
    text: () => ({ section: enCatalog.wordFilter.section, errors: enCatalog.scopedSpaces }),
    ...overrides,
  };
  return { queue: createReviewQueue(deps), deps, toasts, questions };
}

async function ready(queue: ReviewQueue) {
  await queue.start();
}

describe("reading the queue", () => {
  it("shows the held messages once read", async () => {
    const { queue } = setup();
    expect(queue.getState().phase).toBe("loading");
    await ready(queue);
    expect(queue.getState().phase).toBe("ready");
    expect(queue.getState().held).toEqual([ONE, TWO]);
  });

  it("says an empty queue is empty, not loading", async () => {
    const { queue } = setup({ list: vi.fn(async () => []) });
    await ready(queue);
    expect(queue.getState()).toMatchObject({ phase: "ready", held: [] });
  });

  it("is an error when the first read fails, and a retry starts over", async () => {
    const list = vi.fn().mockRejectedValueOnce({ code: "scoped_rejected" }).mockResolvedValue([ONE]);
    const { queue } = setup({ list });
    await ready(queue);
    expect(queue.getState()).toMatchObject({ phase: "error", errorCode: "scoped_rejected" });
    await queue.restart();
    expect(queue.getState()).toMatchObject({ phase: "ready", held: [ONE] });
  });

  it("keeps a queue already read when a later read fails", async () => {
    const list = vi.fn().mockResolvedValueOnce([ONE]).mockRejectedValue({ code: "scoped_internal" });
    const { queue } = setup({ list });
    await ready(queue);
    await queue.read();
    expect(queue.getState()).toMatchObject({ phase: "ready", held: [ONE], errorCode: null });
  });

  it("reads once more when a read is asked for while one is out", async () => {
    const first = deferred<readonly ScopedHeldMessage[]>();
    const list = vi.fn().mockReturnValueOnce(first.promise).mockResolvedValue([TWO]);
    const { queue } = setup({ list });
    const started = queue.start();
    await queue.read();
    first.resolve([ONE]);
    await started;
    await vi.waitFor(() => expect(queue.getState().held).toEqual([TWO]));
    expect(list).toHaveBeenCalledTimes(2);
  });

  it("drops an answer that lands after the queue was stopped (another Space)", async () => {
    const late = deferred<readonly ScopedHeldMessage[]>();
    const { queue } = setup({ list: vi.fn(() => late.promise) });
    const started = queue.start();
    queue.stop();
    late.resolve([ONE]);
    await started;
    expect(queue.getState().phase).toBe("loading");
  });

  it("tells the view about each change, until the view stops listening", async () => {
    const { queue } = setup();
    const listener = vi.fn();
    const stop = queue.subscribe(listener);
    await ready(queue);
    expect(listener).toHaveBeenCalled();
    stop();
    listener.mockClear();
    await queue.read();
    expect(listener).not.toHaveBeenCalled();
  });
});

describe("approving", () => {
  it("approves the revision held, says so, and reads the queue again", async () => {
    const { queue, deps, toasts } = setup();
    await ready(queue);
    await queue.approve(ONE.message.createOperationId);
    expect(deps.approve).toHaveBeenCalledWith(ONE);
    expect(toasts).toEqual([{ tone: "positive", title: "Message approved." }]);
    await vi.waitFor(() => expect(deps.list).toHaveBeenCalledTimes(2));
    expect(queue.getState().busy).toEqual({});
  });

  it("looks busy for the row while the backend answers, and takes no second press", async () => {
    const answer = deferred<{ ok: true }>();
    const approve = vi.fn(() => answer.promise);
    const { queue } = setup({ approve });
    await ready(queue);
    const first = queue.approve(ONE.message.createOperationId);
    expect(queue.getState().busy).toEqual({ [ONE.message.createOperationId]: "approving" });
    await queue.approve(ONE.message.createOperationId);
    expect(approve).toHaveBeenCalledTimes(1);
    // Another row is not held up.
    const second = queue.approve(TWO.message.createOperationId);
    expect(approve).toHaveBeenCalledTimes(2);
    answer.resolve({ ok: true });
    await Promise.all([first, second]);
  });

  it("says a revision that waits no more waits no more, instead of failing, and reads again", async () => {
    const approve = vi.fn(async () => ({ ok: false as const, errorCode: "scoped_not_found" }));
    const { queue, deps, toasts } = setup({ approve });
    await ready(queue);
    await queue.approve(ONE.message.createOperationId);
    expect(toasts).toEqual([{ tone: "info", title: "That message no longer waits for review." }]);
    await vi.waitFor(() => expect(deps.list).toHaveBeenCalledTimes(2));
  });

  it("names the refusal in words, with a retry that approves again", async () => {
    const approve = vi
      .fn()
      .mockResolvedValueOnce({ ok: false as const, errorCode: "scoped_rejected" })
      .mockResolvedValue({ ok: true as const });
    const { queue, toasts } = setup({ approve });
    await ready(queue);
    await queue.approve(ONE.message.createOperationId);
    expect(toasts[0]).toMatchObject({
      tone: "danger",
      title: "Couldn't approve the message.",
      description: enCatalog.scopedSpaces.errorMessage("scoped_rejected"),
    });
    await toasts[0]?.action?.onAction();
    await vi.waitFor(() => expect(approve).toHaveBeenCalledTimes(2));
  });

  it("does nothing for a message that already left the queue", async () => {
    const { queue, deps } = setup();
    await ready(queue);
    await queue.approve("f".repeat(64));
    expect(deps.approve).not.toHaveBeenCalled();
  });

  it("drops the answer of an approval that lands after the queue was stopped", async () => {
    const answer = deferred<{ ok: true }>();
    const { queue, toasts } = setup({ approve: vi.fn(() => answer.promise) });
    await ready(queue);
    const pending = queue.approve(ONE.message.createOperationId);
    queue.stop();
    answer.resolve({ ok: true });
    await pending;
    expect(toasts).toEqual([]);
  });
});

describe("deleting", () => {
  it("asks first, in danger, in plain words, and deletes once it is accepted", async () => {
    const { queue, deps, toasts, questions } = setup();
    await ready(queue);
    await queue.remove(ONE.message.createOperationId);
    expect(questions).toHaveLength(1);
    expect(questions[0]).toMatchObject({
      title: "Delete this held message?",
      confirmLabel: "Delete message",
      tone: "danger",
    });
    expect(questions[0]?.description).toContain("deleted for everyone, its author included");
    expect(deps.remove).toHaveBeenCalledWith(ONE);
    expect(toasts).toEqual([{ tone: "positive", title: "Message deleted." }]);
    await vi.waitFor(() => expect(deps.list).toHaveBeenCalledTimes(2));
  });

  it("deletes nothing when the question is declined", async () => {
    const { queue, deps } = setup({}, "cancelled");
    await ready(queue);
    await queue.remove(ONE.message.createOperationId);
    expect(deps.remove).not.toHaveBeenCalled();
    expect(queue.getState().busy).toEqual({});
  });

  it("names the refusal in words, with a retry", async () => {
    const remove = vi.fn(async () => ({ ok: false as const, errorCode: "scoped_rejected" }));
    const { queue, toasts } = setup({ remove });
    await ready(queue);
    await queue.remove(ONE.message.createOperationId);
    expect(toasts[0]).toMatchObject({ tone: "danger", title: "Couldn't delete the message." });
    expect(toasts[0]?.action?.label).toBe("Retry");
  });

  it("asks nothing about a message that left the queue while the question was being opened", async () => {
    const { queue, deps, questions } = setup();
    await ready(queue);
    const list = vi.mocked(deps.list);
    list.mockResolvedValue([TWO]);
    // The question's own target check runs against the queue as it stands when it opens.
    const opening = queue.remove(ONE.message.createOperationId);
    await queue.read();
    await opening;
    expect(questions).toHaveLength(1);
    expect(questions[0]?.target?.invalidatedMessage).toBe("That message is gone already.");
    expect(questions[0]?.target?.isCurrent()).toBe(false);
  });

  it("takes one action per row at a time", async () => {
    const answer = deferred<{ ok: true }>();
    const { queue, deps } = setup({ remove: vi.fn(() => answer.promise) });
    await ready(queue);
    const first = queue.remove(ONE.message.createOperationId);
    await vi.waitFor(() => expect(queue.getState().busy[ONE.message.createOperationId]).toBe("deleting"));
    await queue.approve(ONE.message.createOperationId);
    await queue.remove(ONE.message.createOperationId);
    expect(deps.approve).not.toHaveBeenCalled();
    expect(deps.remove).toHaveBeenCalledTimes(1);
    answer.resolve({ ok: true });
    await first;
  });
});

describe("approving and deleting several", () => {
  const ONE_KEY = ONE.message.createOperationId;
  const TWO_KEY = TWO.message.createOperationId;

  it("approves each picked message and says so once", async () => {
    const { queue, deps, toasts } = setup();
    await ready(queue);
    await queue.approveMany([ONE_KEY, TWO_KEY]);
    expect(deps.approve).toHaveBeenCalledTimes(2);
    expect(toasts).toEqual([{ tone: "positive", title: "2 messages approved." }]);
    expect(queue.getState().busy).toEqual({});
    await vi.waitFor(() => expect(deps.list).toHaveBeenCalledTimes(2));
  });

  it("marks every picked row busy while the backend works through them", async () => {
    const answer = deferred<{ ok: true }>();
    const { queue } = setup({ approve: vi.fn(() => answer.promise) });
    await ready(queue);
    const running = queue.approveMany([ONE_KEY, TWO_KEY]);
    expect(queue.getState().busy).toEqual({ [ONE_KEY]: "approving", [TWO_KEY]: "approving" });
    answer.resolve({ ok: true });
    await running;
  });

  it("counts a message that no longer waits as handled and reports the ones that failed", async () => {
    const approve = vi
      .fn()
      .mockResolvedValueOnce({ ok: false as const, errorCode: "scoped_not_found" })
      .mockResolvedValueOnce({ ok: false as const, errorCode: "scoped_rejected" });
    const { queue, toasts } = setup({ approve });
    await ready(queue);
    await queue.approveMany([ONE_KEY, TWO_KEY]);
    expect(toasts).toEqual([
      { tone: "danger", title: "1 approved, 1 couldn't be approved.", dedupeKey: "held-approve-many" },
    ]);
  });

  it("skips a message that left the queue or has an action out", async () => {
    const { queue, deps } = setup();
    await ready(queue);
    await queue.approveMany(["f".repeat(64)]);
    expect(deps.approve).not.toHaveBeenCalled();
  });

  it("asks once, naming how many, then deletes each and says so once", async () => {
    const { queue, deps, toasts, questions } = setup();
    await ready(queue);
    await queue.removeMany([ONE_KEY, TWO_KEY]);
    expect(questions).toHaveLength(1);
    expect(questions[0]).toMatchObject({
      title: "Delete 2 held messages?",
      confirmLabel: "Delete 2 messages",
      tone: "danger",
    });
    expect(deps.remove).toHaveBeenCalledTimes(2);
    expect(toasts).toEqual([{ tone: "positive", title: "2 messages deleted." }]);
  });

  it("deletes nothing when the question is declined, or when a picked message left meanwhile", async () => {
    const declined = setup({}, "cancelled");
    await ready(declined.queue);
    await declined.queue.removeMany([ONE_KEY, TWO_KEY]);
    expect(declined.deps.remove).not.toHaveBeenCalled();

    const { queue, deps, questions } = setup();
    await ready(queue);
    vi.mocked(deps.list).mockResolvedValue([TWO]);
    const opening = queue.removeMany([ONE_KEY, TWO_KEY]);
    await queue.read();
    await opening;
    expect(questions[0]?.target?.isCurrent()).toBe(false);
  });

  it("reports how many could not be deleted", async () => {
    const remove = vi
      .fn()
      .mockResolvedValueOnce({ ok: true as const })
      .mockResolvedValueOnce({ ok: false as const, errorCode: "scoped_rejected" });
    const { queue, toasts } = setup({ remove });
    await ready(queue);
    await queue.removeMany([ONE_KEY, TWO_KEY]);
    expect(toasts).toEqual([
      { tone: "danger", title: "1 deleted, 1 couldn't be deleted.", dedupeKey: "held-delete-many" },
    ]);
  });
});
