import { toast } from "../../shared/ui/overlay/toast";
vi.mock("../../shared/ui/overlay/toast", () => ({ toast: { show: vi.fn() } }));
import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { createSendQueue, nextLocalSendId, type SendQueue } from "../../state/sendQueue";

import { askDiscardSend, isFailedSend } from "./discardSend";

/** Lets the queue's loop run past its awaits. */
async function settle() {
  for (let round = 0; round < 5; round += 1) await Promise.resolve();
}

/**
 * A queue whose sends fail until `works` is set, so a row can be failed, retried and sent; with
 * `hangs`, a send never answers and its row stays a sending one.
 */
function queueOf(hangs = false) {
  const state = { works: false };
  const queue: SendQueue<string> = createSendQueue<string, string>({
    keyOf: (target) => target,
    send: async (_target, text) => {
      if (hangs) return new Promise<string>(() => undefined);
      if (!state.works) throw { code: "message_send_failed" };
      return `sent:${text}`;
    },
    confirmationIdOf: (result) => result,
    onSent: () => undefined,
    errorCodeOf: () => "message_send_failed",
    now: () => 1_700_000_000_000,
    newLocalId: nextLocalSendId,
  });
  return { queue, state };
}

async function failedRow(text = "on my way") {
  const made = queueOf();
  const localId = made.queue.enqueue("channel", text);
  await settle();
  expect(made.queue.store.getState().status[localId]?.state).toBe("failed");
  return { ...made, localId };
}

/** The shared confirm with a fixed answer; `during` runs while the question is open. */
function asking(status: ConfirmResult<unknown>["status"], during?: () => void) {
  const requests: ConfirmRequest<unknown>[] = [];
  const confirm: Confirm = async <R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> => {
    requests.push(request as ConfirmRequest<unknown>);
    during?.();
    if (status === "confirmed" && request.action) {
      const result = await request.action(new AbortController().signal);
      return result.ok ? { status: "confirmed", value: result.value } : { status: "invalidated" };
    }
    return { status } as ConfirmResult<R>;
  };
  return { confirm, requests };
}

describe("askDiscardSend", () => {
  it("asks a danger question that says the message is lost for good", async () => {
    const { queue, localId } = await failedRow();
    const { confirm, requests } = asking("cancelled");
    await askDiscardSend(confirm, queue, localId, enCatalog.composer);
    expect(requests).toHaveLength(1);
    expect(requests[0]?.title).toBe("Discard this message?");
    expect(requests[0]?.description).toContain("can't be undone");
    expect(requests[0]?.confirmLabel).toBe("Discard message");
    expect(requests[0]?.tone).toBe("danger");
  });

  it("asks in Turkish too", async () => {
    const { queue, localId } = await failedRow();
    const { confirm, requests } = asking("cancelled");
    await askDiscardSend(confirm, queue, localId, trCatalog.composer);
    expect(requests[0]?.title).toBe("Bu mesaj atılsın mı?");
    expect(requests[0]?.confirmLabel).toBe("Mesajı at");
  });

  it("drops the failed message only once the person says yes", async () => {
    const { queue, localId } = await failedRow();
    const { confirm } = asking("confirmed");
    await expect(askDiscardSend(confirm, queue, localId, enCatalog.composer)).resolves.toBe(true);
    expect(queue.store.getState().rows["channel"]).toBeUndefined();
    expect(queue.store.getState().status[localId]).toBeUndefined();
  });

  it("keeps the message on Cancel and on Escape", async () => {
    for (const status of ["cancelled", "invalidated"] as const) {
      const { queue, localId } = await failedRow();
      const { confirm } = asking(status);
      await expect(askDiscardSend(confirm, queue, localId, enCatalog.composer)).resolves.toBe(false);
      expect(isFailedSend(queue, localId)).toBe(true);
    }
  });

  it("closes the question by itself once the row is no longer a failed one", async () => {
    const { queue, state, localId } = await failedRow();
    const { confirm, requests } = asking("cancelled");
    await askDiscardSend(confirm, queue, localId, enCatalog.composer);
    const target = requests[0]?.target;
    expect(target?.key).toBe(`discard-send:${localId}`);
    expect(target?.isCurrent()).toBe(true);
    expect(target?.invalidatedMessage).toBe("That message changed while you were deciding.");
    // Sent again from somewhere else while the question is open: nothing is left to discard.
    state.works = true;
    queue.retry(localId);
    await settle();
    expect(target?.isCurrent()).toBe(false);
  });

  it("reads the row again at the yes: a message sent again meanwhile is not dropped", async () => {
    const { queue, state, localId } = await failedRow();
    const { confirm } = asking("confirmed", () => {
      state.works = true;
      queue.retry(localId);
    });
    await expect(askDiscardSend(confirm, queue, localId, enCatalog.composer)).resolves.toBe(false);
    await settle();
    expect(queue.store.getState().status[localId]?.state).toBe("sent");
  });

  it("drops it once when the button is pressed twice", async () => {
    const { queue, localId } = await failedRow();
    const { confirm } = asking("confirmed");
    const first = askDiscardSend(confirm, queue, localId, enCatalog.composer);
    const second = askDiscardSend(confirm, queue, localId, enCatalog.composer);
    await expect(Promise.all([first, second])).resolves.toEqual([true, false]);
  });

  it("never touches a row that is not failed", async () => {
    const made = queueOf(true);
    const localId = made.queue.enqueue("channel", "still going");
    expect(made.queue.store.getState().status[localId]?.state).toBe("sending");
    const { confirm } = asking("confirmed");
    await expect(askDiscardSend(confirm, made.queue, localId, enCatalog.composer)).resolves.toBe(false);
    expect(made.queue.store.getState().rows["channel"]).toHaveLength(1);
  });
});

it("awaits durable deletion in the confirmation action and reports a failure without dropping the row", async () => {
  const error = { code: "pending_sends_failed" };
  const queue = createSendQueue<string, string>({ keyOf: target => target,
    send: async () => { throw error; }, confirmationIdOf: value => value, onSent: () => {},
    errorCodeOf: () => error.code, now: () => 1, newLocalId: nextLocalSendId,
    durability: { keeps: () => true, newRequestId: () => "durable", put: async () => {},
      mark: async () => {}, discard: async () => { throw error; } },
  });
  const id = await queue.submit("channel", "private message"); await settle();
  const { confirm, requests } = asking("confirmed");
  await expect(askDiscardSend(confirm, queue, id, enCatalog.composer)).resolves.toBe(false);
  expect(requests[0]?.action).toBeDefined();
  expect(queue.store.getState().status[id]).toMatchObject({ state: "failed", discard: "failed" });
  expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({ title: enCatalog.composer.discardSendFailed, tone: "danger" }));
});
