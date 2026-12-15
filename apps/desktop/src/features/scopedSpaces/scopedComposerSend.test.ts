// G0: a channel message from Enter to the Tauri boundary, with a picked private channel (#220). The
// composer's glue is the one `ScopedComposer` runs -- its field registered with `textSends` while it
// shows the channel, its draft (text and picks) kept by `keepScopedDraft` after every change, the
// picker's span from `applyChannel`/`pickedReference` -- over the production pieces: the kept-draft
// readers (`scopedDrafts.ts`), the send flow (`textSend.ts`), the channel queue with its native
// durability and intent writer, `sendScoped`, and a restart's hydration. Only `invoke` is faked:
// the native store of waiting messages and the send command.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import type { PendingSendRecord } from "../../bridge/pendingSendsBridge";
import { listPendingSends } from "../../bridge/pendingSendsBridge";
import type { SpaceReference } from "../../state/sendIntents";
import { createSendQueue, type SendQueue } from "../../state/sendQueue";
import { applyChannel, findChannelToken } from "../composer/channelModel";
import { fittingReferences, type ComposerDraft } from "../composer/composerDraft";
import { hydrateDurableSends } from "../composer/durableSends";
import { adjustReferences, pickedReference, referencesForSend } from "../composer/referenceModel";
import { textSends, type DraftField } from "../composer/textSend";
import { directSendDependencies } from "../messages/directSendQueue";

import {
  scopedSendDependencies,
  scopedSendDurability,
  sendScoped,
  type ScopedSendTarget,
} from "./scopedSendQueue";
import { keepScopedDraft, scopedDraft, scopedDraftRevision, scopedKeptDraft, scopedSentKey } from "./scopedDrafts";

vi.mock("@tauri-apps/api/core", async (load) => ({
  ...await load<typeof import("@tauri-apps/api/core")>(),
  invoke: vi.fn(),
}));
vi.mock("./scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: vi.fn() }));
vi.mock("../messages/ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { loadNewest: vi.fn(), refreshAfterSend: vi.fn() },
}));

const ACCOUNT = "a".repeat(64);
const SPACE = "d".repeat(64);
const NEWS = "1".repeat(64);
const STAFF = "2".repeat(64);
let channelCounter = 0;

/** A fresh channel per case: the send flow's revisions and fields are the app's own, module-wide. */
function nextChannel(): string {
  channelCounter += 1;
  return channelCounter.toString(16).padStart(64, "e");
}

interface SendCall { text: string; references: SpaceReference[]; requestId: string }

/** The native side as `invoke` reaches it: kept rows (writes held while `hold` is set) and sends. */
const native = {
  rows: [] as PendingSendRecord[],
  sends: [] as SendCall[],
  gate: null as null | { promise: Promise<void>; resolve(): void; reject(error: unknown): void },
  refuse: null as null | { code: string },
};

function holdWrites() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((ok, fail) => { resolve = ok; reject = fail; });
  native.gate = { promise, resolve, reject };
  return native.gate;
}

beforeEach(() => {
  native.rows = [];
  native.sends = [];
  native.gate = null;
  native.refuse = null;
  vi.mocked(invoke).mockReset().mockImplementation(async (command: string, args?: unknown) => {
    const input = (args ?? {}) as Record<string, unknown>;
    switch (command) {
      case "pending_sends_put": {
        const gate = native.gate;
        if (gate !== null) await gate.promise;
        if (native.refuse !== null) throw native.refuse;
        native.rows.push({
          requestId: input.requestId as string, intent: input.intent as string, state: "queued", errorCode: null, createdAtMs: 1,
        });
        return null;
      }
      case "pending_sends_list":
        return native.rows.map((row) => ({ ...row }));
      case "pending_sends_mark": {
        const row = native.rows.find((held) => held.requestId === input.requestId);
        if (row !== undefined) {
          row.state = input.failed === true ? "failed" : "queued";
          row.errorCode = (input.errorCode as string | null) ?? null;
        }
        return row !== undefined;
      }
      case "pending_sends_discard": {
        const before = native.rows.length;
        native.rows = native.rows.filter((row) => row.requestId !== input.requestId);
        return native.rows.length !== before;
      }
      case "scoped_send_message": {
        const requestId = input.requestId as string;
        native.sends.push({ text: input.text as string, references: (input.references as SpaceReference[]) ?? [], requestId });
        // The commit drops the kept row in the same write.
        native.rows = native.rows.filter((row) => row.requestId !== requestId);
        const index = native.sends.length.toString(16);
        return { messageId: index.padStart(64, "0"), operationId: index.padStart(64, "f") };
      }
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
});

async function settle() {
  for (let round = 0; round < 20; round += 1) await Promise.resolve();
}

function channelQueue(heldAtStart = false): SendQueue<ScopedSendTarget> {
  return createSendQueue({ ...scopedSendDependencies(sendScoped, vi.fn(), scopedSendDurability), heldAtStart });
}

/** One channel composer as `ScopedComposer` wires it, for the channel `channelId`. */
function channelComposer(channelId: string, queue: SendQueue<ScopedSendTarget>) {
  let shown = true;
  const state = { draft: scopedDraft(SPACE, channelId), revision: scopedDraftRevision(SPACE, channelId) };
  // The composer's effect: the draft outlives it, picks included.
  const persist = () => keepScopedDraft(SPACE, channelId, state.draft, state.revision);
  const field: DraftField = {
    update(change, revision) {
      if (!shown) return false;
      state.draft = change(state.draft);
      state.revision = revision;
      persist();
      return true;
    },
  };
  const detach = textSends.attach(scopedSentKey(SPACE, channelId), field);
  const set = (text: string) => {
    state.draft = { text, references: fittingReferences(text, adjustReferences(state.draft.text, text, state.draft.references)) };
    persist();
  };
  return {
    get draft(): ComposerDraft { return state.draft; },
    type(text: string) { set(text); },
    /** Types "#" and the start of `name` at the end, then picks the channel from the list. */
    pick(name: string, channelIdPicked: string) {
      set(`${state.draft.text}#${name.slice(0, 2)}`);
      const token = findChannelToken(state.draft.text, state.draft.text.length)!;
      const result = applyChannel(state.draft.text, token, { channelId: channelIdPicked, name });
      const reference = pickedReference(token.start, "#", name, "channel", channelIdPicked);
      state.draft = {
        text: result.value,
        references: [
          ...state.draft.references.filter((held) => held.end <= reference.start || held.start >= reference.end),
          reference,
        ].sort((left, right) => left.start - right.start),
      };
      persist();
    },
    leave() { shown = false; detach(); },
    enter() {
      const submitted = state.draft;
      const trimmed = submitted.text.trim();
      if (trimmed.length === 0) return Promise.resolve("empty" as const);
      const references = referencesForSend(submitted.text, trimmed, submitted.references);
      return textSends.send({
        key: scopedSentKey(SPACE, channelId),
        submitted,
        kept: scopedKeptDraft(SPACE, channelId),
        keep: () => queue.submit({ spaceId: SPACE, channelId, ...(references.length === 0 ? {} : { references }) }, trimmed),
      });
    },
  };
}

const ref = (start: number, name: string, id: string): SpaceReference =>
  ({ start, end: start + 1 + name.length, kind: "channel", id });

describe("a picked private channel from Enter to the send command (G0)", () => {
  it("keeps each pick's span when the next is picked while the first is being kept (finding 1)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.pick("news", NEWS);
    const gate = holdWrites();
    const first = view.enter();
    view.pick("staff", STAFF);
    expect(view.draft).toEqual({ text: "#staff ", references: [ref(0, "staff", STAFF)] });
    gate.resolve();
    native.gate = null;
    await first;
    await view.enter();
    await settle();
    expect(native.sends.map(({ text, references }) => ({ text, references }))).toEqual([
      { text: "#news", references: [ref(0, "news", NEWS)] },
      { text: "#staff", references: [ref(0, "staff", STAFF)] },
    ]);
  });

  it("sends an accepted draft once when the channel is reopened during its keep (finding 2)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.pick("staff", STAFF);
    const gate = holdWrites();
    const sending = view.enter();
    view.leave();
    const reopened = channelComposer(channel, queue);
    expect(reopened.draft.text).toBe("");
    gate.resolve();
    await sending;
    expect(reopened.draft.text).toBe("");
    expect(await reopened.enter()).toBe("empty");
    await settle();
    expect(native.sends.map(({ text, references }) => ({ text, references }))).toEqual([
      { text: "#staff", references: [ref(0, "staff", STAFF)] },
    ]);
  });

  it("gives a refused draft its pick back after a switch away and back, so the retry carries it (finding 2)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.pick("staff", STAFF);
    const gate = holdWrites();
    const sending = view.enter();
    view.leave();
    gate.reject({ code: "pending_send_storage_failed" });
    await expect(sending).rejects.toEqual({ code: "pending_send_storage_failed" });
    native.gate = null;
    const reopened = channelComposer(channel, queue);
    expect(reopened.draft).toEqual({ text: "#staff ", references: [ref(0, "staff", STAFF)] });
    await reopened.enter();
    await settle();
    expect(native.sends.map(({ text, references }) => ({ text, references }))).toEqual([
      { text: "#staff", references: [ref(0, "staff", STAFF)] },
    ]);
  });

  it("gives a refused draft and its pick back into the composer that reopened during the keep (finding 2)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.pick("staff", STAFF);
    const gate = holdWrites();
    const sending = view.enter();
    view.leave();
    const reopened = channelComposer(channel, queue);
    reopened.pick("news", NEWS);
    gate.reject({ code: "pending_send_storage_failed" });
    await expect(sending).rejects.toEqual({ code: "pending_send_storage_failed" });
    native.gate = null;
    expect(reopened.draft).toEqual({
      text: "#staff \n#news ",
      references: [ref(0, "staff", STAFF), ref(8, "news", NEWS)],
    });
    await reopened.enter();
    await settle();
    expect(native.sends.map(({ text, references }) => ({ text, references }))).toEqual([
      { text: "#staff \n#news", references: [ref(0, "staff", STAFF), ref(8, "news", NEWS)] },
    ]);
  });

  it("keeps the words typed after Enter when the channel is left and the keep is accepted (finding 3)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.pick("news", NEWS);
    const gate = holdWrites();
    const sending = view.enter();
    view.type("next message");
    view.leave();
    gate.resolve();
    await sending;
    expect(channelComposer(channel, queue).draft.text).toBe("next message");
  });

  it("gives the text back ahead of the words typed after Enter when the channel is left (finding 3)", async () => {
    const channel = nextChannel();
    const queue = channelQueue();
    const view = channelComposer(channel, queue);
    view.type("first");
    const gate = holdWrites();
    const sending = view.enter();
    view.type("second");
    view.leave();
    gate.reject({ code: "pending_sends_full" });
    await expect(sending).rejects.toEqual({ code: "pending_sends_full" });
    expect(channelComposer(channel, queue).draft.text).toBe("first\nsecond");
    expect(native.sends).toEqual([]);
  });

  it("survives a restart exactly once, with its private channel's span (FE-02)", async () => {
    const channel = nextChannel();
    // The app quits before the queue sends: it stays held, as at a launch whose reload never ended.
    const before = channelQueue(true);
    const view = channelComposer(channel, before);
    view.pick("staff", STAFF);
    view.type(`${view.draft.text}meeting`);
    expect(await view.enter()).toBe("sent");
    expect(native.sends).toEqual([]);
    expect(native.rows).toHaveLength(1);
    const after = { direct: createSendQueue({ ...directSendDependencies(vi.fn(), vi.fn()), heldAtStart: true }), scoped: channelQueue(true) };
    await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, after, () => true, () => undefined);
    await settle();
    // A second launch finds nothing left: the commit dropped the kept row.
    await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, after, () => true, () => undefined);
    await settle();
    expect(native.sends.map(({ text, references }) => ({ text, references }))).toEqual([
      { text: "#staff meeting", references: [ref(0, "staff", STAFF)] },
    ]);
    expect(native.rows).toEqual([]);
  });
});
