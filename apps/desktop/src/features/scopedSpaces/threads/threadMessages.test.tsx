// A thread's messages as its panel reads them: the window (`threadWindow.ts`) behind the real hook,
// driven by the backend's change notices.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import { scopedThreadMessages } from "../../../bridge/scopedThreadsBridge";
import type { AppInvalidatedEvent } from "../../../bridge/stateEvents";
import { installMiniDom } from "../../../test/miniDom";
import { announceThreadReaction } from "./threadReactionPatches";
import { useThreadMessages, type ThreadMessagesView } from "./useScopedThreadData";

const world = vi.hoisted(() => ({ hear: null as ((event: AppInvalidatedEvent) => void) | null }));
vi.mock("../../../bridge/stateEvents", async (original) => ({
  ...(await original<typeof import("../../../bridge/stateEvents")>()),
  listenForInvalidations: async (hear: (event: AppInvalidatedEvent) => void) => { world.hear = hear; return () => { world.hear = null; }; },
}));
vi.mock("../../../bridge/scopedThreadsBridge", () => ({ scopedThreadMessages: vi.fn() }));

const SPACE = "a".repeat(64), CHANNEL = "b".repeat(64), ANCHOR = "9".repeat(64);
const id = (at: number) => at.toString(16).padStart(64, "0");
const reply = (at: number): ScopedMessage => ({
  messageId: id(at), createOperationId: id(at), authorAccountId: "d".repeat(64), authorDeviceId: "e".repeat(64),
  createdAtMs: at, edited: false, content: { kind: "available", text: "hi", attachments: [] }, delivery: null,
  reactions: [], pinned: false, blockedAuthor: false, replyTo: null,
});

let newest: number;
let view: ThreadMessagesView;
let root: Root;
function Thread() {
  view = useThreadMessages(SPACE, CHANNEL, ANCHOR);
  return null;
}
const held = () => view.messages.map((message) => message.createdAtMs);
const down = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, index) => from - index);
/** The backend says the thread changed; the gap that paces the reads passes. */
const changed = () => act(async () => {
  world.hear!({ revision: 1, accountId: null, sessionId: 1, full: false, fullCause: null,
    scopes: [{ kind: "spaceThread", spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR }] });
  await vi.advanceTimersByTimeAsync(5_000);
});

beforeEach(async () => {
  vi.useFakeTimers();
  newest = 120;
  vi.mocked(scopedThreadMessages).mockReset().mockImplementation(async (_space, _channel, _anchor, before, limit) => {
    const top = before === null ? newest : Number.parseInt(before, 16) - 1;
    const bottom = Math.max(1, top - limit + 1);
    return { messages: down(top, bottom).map(reply), nextCursor: bottom > 1 ? id(bottom) : null, locked: false };
  });
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  await act(async () => root.render(<Thread />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("stays whole when replies arrive after older ones were loaded", async () => {
  expect(view.status).toBe("ready");
  await act(async () => { await view.loadOlder(); });
  expect(held()).toEqual(down(120, 21));
  newest = 121;
  await changed();
  expect(held()).toEqual(down(121, 21));
  newest = 200;
  await changed();
  expect(held()).toEqual(down(200, 21));
  await act(async () => { await view.loadOlder(); });
  expect(held()).toEqual(down(200, 1));
  expect(view.hasOlder).toBe(false);
});

it("shows the reader's own reaction on a retained row until a read brings the row", async () => {
  await act(async () => { await view.loadOlder(); });
  await act(async () => view.noteReader(id(30)));
  await act(async () => announceThreadReaction({ spaceId: SPACE, channelId: CHANNEL, messageId: id(40), emoji: "x", present: true }));
  const chips = () => view.messages.find((message) => message.messageId === id(40))!.reactions;
  expect(chips()).toHaveLength(1);
  await changed();
  expect(chips()).toHaveLength(0);
});
