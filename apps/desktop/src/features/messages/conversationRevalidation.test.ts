// Audit FE-01, the DM half, at the conversation store: DMs on older loaded pages, and in a window
// paged far up past its bound (`archive`), see later edits and deletions -- the reader's own at
// once, another device's once the reader looks at them -- and a conversation's rows stay under a
// byte bound as well as the 8-page / 800-row one. The backend is a small in-memory conversation
// that pages exactly as `get_conversation_page` and `get_conversation_page_around` do (newest
// first by creation time then archive sequence, 50 a page, half a page newer around a DM).

import { describe, expect, it, vi } from "vitest";

import type {
  ConversationAroundResponse,
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";

import { conversationKey, createConversationStore } from "./conversationStore";
import { CONVERSATION_MAX_RETAINED_BYTES } from "./conversationWindow";
import { ConversationQueryAdapter, type ConversationBridge } from "./ConversationQueryAdapter";

const ACCOUNT = "account";
const PEER = "peer";
const KEY = conversationKey(ACCOUNT, PEER);
const PAGE = 50;

function deliveryOf(seq: number): string {
  return seq.toString(16).padStart(32, "0");
}

interface Row {
  seq: number;
  text: string;
  editedAtMs: number | null;
}

/** One conversation's archive, oldest first, read the way the backend reads it. */
function fakeConversation(count: number, text: (seq: number) => string = (seq) => `dm ${seq}`) {
  let rows: Row[] = Array.from({ length: count }, (_, index) => ({
    seq: index + 1,
    text: text(index + 1),
    editedAtMs: null,
  }));
  let revision = 1;
  const view = (row: Row): ConversationMessageSnapshot => ({
    direction: row.seq % 2 === 0 ? "outgoing" : "incoming",
    peerAccountId: PEER,
    deliveryId: deliveryOf(row.seq),
    packetId: `packet-${row.seq}`,
    createdAtMs: 1_000_000 + row.seq * 1_000,
    admittedAtMs: 1_000_000 + row.seq * 1_000 + 10,
    archiveSeq: String(row.seq),
    pageCursor: String(row.seq),
    text: row.text,
    editedAtMs: row.editedAtMs,
    replyTo: null,
    attachments: [],
    reactions: [],
  });
  const conversation = {
    reads: 0,
    get rows() {
      return rows;
    },
    append() {
      rows = [...rows, { seq: (rows.at(-1)?.seq ?? 0) + 1, text: "new", editedAtMs: null }];
      revision += 1;
    },
    edit(seq: number, value: string) {
      rows = rows.map((row) => (row.seq === seq ? { ...row, text: value, editedAtMs: 5 } : row));
      revision += 1;
    },
    remove(seq: number) {
      rows = rows.filter((row) => row.seq !== seq);
      revision += 1;
    },
    bridge: {
      getPage: vi.fn(async (_: string, beforeSeq: string | null): Promise<ConversationPageResponse> => {
        conversation.reads += 1;
        const older = rows.filter((row) => beforeSeq === null || row.seq < Number(beforeSeq));
        const page = older.slice(-PAGE).reverse();
        return {
          revision,
          messages: page.map(view),
          nextBeforeSeq: older.length > PAGE ? String(page.at(-1)?.seq) : null,
          readThroughSeq: null, readThroughCreatedAtMs: null,
        };
      }),
      getAround: vi.fn(async (_: string, deliveryId: string): Promise<ConversationAroundResponse> => {
        conversation.reads += 1;
        const index = rows.findIndex((row) => deliveryOf(row.seq) === deliveryId);
        if (index < 0) throw { code: "message_history_failed" };
        const newer = PAGE / 2;
        const end = rows.length - 1 - index > newer ? index + 1 + newer : rows.length;
        const start = Math.max(0, end - PAGE);
        const page = rows.slice(start, end).reverse();
        return {
          revision,
          messages: page.map(view),
          nextBeforeSeq: start > 0 ? String(page.at(-1)?.seq) : null,
          readThroughSeq: null, readThroughCreatedAtMs: null,
          hasNewer: end < rows.length,
        };
      }),
      markRead: vi.fn(async () => ({ revision, readThroughSeq: "0" })),
    } satisfies ConversationBridge,
  };
  return conversation;
}

async function opened(conversation: ReturnType<typeof fakeConversation>, pages: number) {
  const store = createConversationStore();
  const adapter = new ConversationQueryAdapter(store, conversation.bridge);
  await adapter.open(ACCOUNT, PEER);
  for (let page = 1; page < pages; page += 1) await adapter.loadOlder(ACCOUNT, PEER);
  return { store, adapter };
}

function shown(store: ReturnType<typeof createConversationStore>, seq: number) {
  return store.getState().entries[KEY]?.messages.find((row) => row.deliveryId === deliveryOf(seq));
}

type Adapter = ConversationQueryAdapter & Record<string, unknown>;

/** What the reader's own edit runs once the backend accepted it. */
async function afterOwnChange(adapter: ConversationQueryAdapter, seq: number): Promise<void> {
  const refresh = (adapter as Adapter).refreshAfterChange;
  if (typeof refresh === "function") await refresh.call(adapter, ACCOUNT, PEER, deliveryOf(seq));
  else await adapter.refreshNewest(ACCOUNT, PEER);
}

/** The reader's top row (what `HubTimeline` reports), or null at the newest; unheard before FE-01. */
function readerAt(adapter: ConversationQueryAdapter, seq: number | null): void {
  const note = (adapter as Adapter).noteReader;
  const row = seq === null ? null : deliveryOf(seq);
  if (typeof note === "function") note.call(adapter, ACCOUNT, PEER, row);
}

let revision = 100;
function changed(adapter: ConversationQueryAdapter): void {
  revision += 1;
  void adapter.invalidateNewest(ACCOUNT, PEER, revision);
}

describe("FE-01 (DMs): older loaded DMs see later edits and deletions", () => {
  it("the reader's own edit of a DM on an older page shows once it completes", async () => {
    const conversation = fakeConversation(120);
    const { store, adapter } = await opened(conversation, 2);
    expect(shown(store, 40)?.text).toBe("dm 40");
    conversation.edit(40, "fixed typo");

    await afterOwnChange(adapter, 40);

    expect(shown(store, 40)).toMatchObject({ text: "fixed typo", editedAtMs: 5 });
  });

  it("the reader's own edit of a DM paged far up (archive) shows once it completes", async () => {
    const conversation = fakeConversation(1_000);
    const { store, adapter } = await opened(conversation, 10);
    expect(store.getState().entries[KEY]?.window.mode).toBe("archive");
    expect(shown(store, 600)?.text).toBe("dm 600");
    conversation.edit(600, "fixed typo");

    await afterOwnChange(adapter, 600);

    expect(shown(store, 600)).toMatchObject({ text: "fixed typo", editedAtMs: 5 });
  });

  it("another device's edit and delete on an older page show while the reader looks at it", async () => {
    const conversation = fakeConversation(120);
    const { store, adapter } = await opened(conversation, 2);
    readerAt(adapter, 30);
    conversation.edit(32, "edited elsewhere");
    conversation.remove(34);

    changed(adapter);

    await vi.waitFor(() => {
      expect(shown(store, 32)?.text).toBe("edited elsewhere");
      expect(shown(store, 34)).toBeUndefined();
    });
    expect(shown(store, 33)?.text).toBe("dm 33");
  });

  it("another device's edit and delete far up (archive) show while the reader looks", async () => {
    const conversation = fakeConversation(1_000);
    const { store, adapter } = await opened(conversation, 10);
    readerAt(adapter, 600);
    conversation.edit(601, "edited elsewhere");
    conversation.remove(603);

    changed(adapter);

    await vi.waitFor(() => {
      expect(shown(store, 601)?.text).toBe("edited elsewhere");
      expect(shown(store, 603)).toBeUndefined();
    });
    expect(store.getState().entries[KEY]?.window.mode).toBe("archive");
  });

  it("far up (archive), a change at the window's newest end shows to a reader there", async () => {
    const conversation = fakeConversation(1_000);
    const { store, adapter } = await opened(conversation, 10);
    expect(store.getState().entries[KEY]?.messages[0]?.text).toBe("dm 900");
    // At the bottom of an archive window the timeline follows its newest DM: no top row.
    readerAt(adapter, null);
    conversation.edit(899, "edited elsewhere");
    conversation.remove(897);

    changed(adapter);

    await vi.waitFor(() => {
      expect(shown(store, 899)?.text).toBe("edited elsewhere");
      expect(shown(store, 897)).toBeUndefined();
    });
    // The read reaches past the window's newest DM; nothing lands below the reader.
    expect(store.getState().entries[KEY]?.window.mode).toBe("archive");
    expect(store.getState().entries[KEY]?.messages[0]?.text).toBe("dm 900");
    expect(shown(store, 901)).toBeUndefined();
  });

  it("a change the reader is not looking at is read once the reader scrolls to it", async () => {
    const conversation = fakeConversation(120);
    const { store, adapter } = await opened(conversation, 2);
    readerAt(adapter, null);
    conversation.edit(30, "edited elsewhere");
    changed(adapter);
    await vi.waitFor(() => expect(conversation.reads).toBe(3));
    expect(shown(store, 30)?.text).toBe("dm 30");

    readerAt(adapter, 31);

    await vi.waitFor(() => expect(shown(store, 30)?.text).toBe("edited elsewhere"));
    // The rows below the newest page were read again once, when the reader came to them.
    expect(conversation.reads).toBe(4);
  });
});

describe("the conversation window stays bounded by bytes too", () => {
  it("a conversation of long DMs keeps under the byte bound however far it pages", async () => {
    const long = (seq: number) => `${seq} `.padEnd(16_000, "x");
    const conversation = fakeConversation(1_000, long);
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, conversation.bridge);
    await adapter.open(ACCOUNT, PEER);
    let most = 0;
    for (let page = 0; page < 12; page += 1) {
      await adapter.loadOlder(ACCOUNT, PEER);
      const rows = store.getState().entries[KEY]?.messages ?? [];
      most = Math.max(most, rows.reduce((sum, row) => sum + 2 * row.text.length, 0));
    }
    // The pages read hold well over the bound, so it is the bound that keeps the window small.
    expect(12 * PAGE * 2 * 16_000).toBeGreaterThan(2 * CONVERSATION_MAX_RETAINED_BYTES);
    expect(most).toBeLessThanOrEqual(CONVERSATION_MAX_RETAINED_BYTES);
    // A page of them still shows.
    expect(store.getState().entries[KEY]?.messages.length).toBeGreaterThanOrEqual(PAGE);
  });
});
