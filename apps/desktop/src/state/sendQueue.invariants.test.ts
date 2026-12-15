// The send queue's invariants (`sendQueue.ts`, top), checked after every step of the risky sequences:
// a restart mid-send, a slow save with a second Enter, a conversation switch mid-write, a native commit
// reported as failed, a channel list not read yet, a blocked message. Each sequence drives the real
// modules from the composer's draft to the Tauri send command (`test/sendWorld.ts`); only `invoke`
// is faked.

import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  CHANNEL, PEER, STAFF, channelComposer, conversationComposer, holdWrites, installNative, keptIntents, knowChannels,
  native, restart, session, settle, type World,
} from "../test/sendWorld";
import type { SpaceReference } from "./sendIntents";

vi.mock("@tauri-apps/api/core", async (load) => ({
  ...await load<typeof import("@tauri-apps/api/core")>(),
  invoke: vi.fn(),
}));
vi.mock("../features/scopedSpaces/scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: vi.fn() }));
vi.mock("../features/messages/ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { loadNewest: vi.fn(), refreshAfterSend: vi.fn() },
}));

beforeEach(installNative);

const OTHER_CHANNEL = "b".repeat(64);
type Conversation = "a" | "b" | "dm";

interface Entered {
  conversation: Conversation;
  text: string;
  /** The session it was entered in; its draft is gone after a restart. */
  session: number;
  outcome?: string;
}

interface Context {
  world: World;
  session: number;
  entered: Entered[];
  flying: Promise<unknown>[];
  gate: ReturnType<typeof holdWrites> | null;
  check: { pass(passed: boolean): void } | null;
  /** The word filter's answer per conversation, for its next Enter. */
  checks: Map<Conversation, (() => Promise<boolean>) | undefined>;
  /** Each kept request's references, as first seen kept. */
  kept: Map<string, readonly SpaceReference[]>;
}

function composerOf(context: Context, conversation: Conversation) {
  if (conversation === "dm") return { ...conversationComposer(context.world, PEER), checkWith: () => undefined };
  const view = channelComposer(context.world, conversation === "a" ? CHANNEL : OTHER_CHANNEL);
  view.checkWith(context.checks.get(conversation));
  return view;
}

/** Enters the draft as it stands. */
function enterAsIs(context: Context, conversation: Conversation, text: string) {
  const view = composerOf(context, conversation);
  const record: Entered = { conversation, text, session: context.session };
  context.entered.push(record);
  context.flying.push(view.enter().then((outcome) => { record.outcome = outcome; }, (error: { code?: string }) => {
    record.outcome = `refused:${error.code ?? "?"}`;
  }));
}

/** Types `text` after whatever the conversation's draft holds and presses Enter. */
function enter(conversation: Conversation, text: string) {
  return (context: Context) => {
    const view = composerOf(context, conversation);
    view.type(`${view.text}${text}`);
    enterAsIs(context, conversation, text);
  };
}

const step = {
  enter,
  holdWrites: (context: Context) => { context.gate = holdWrites(); },
  releaseWrites: (context: Context) => { context.gate?.resolve(); context.gate = null; native.gate = null; },
  commitThenFail: () => { native.commitThenFail = true; },
  restart: async (context: Context) => {
    context.world = await restart();
    context.session += 1;
  },
  checkWith: (conversation: Conversation, passes: boolean | "held" | null) => (context: Context) => {
    if (passes === null) context.checks.delete(conversation);
    else if (passes === "held") {
      let pass!: (passed: boolean) => void;
      const answer = new Promise<boolean>((resolve) => { pass = resolve; });
      context.check = { pass };
      context.checks.set(conversation, () => answer);
    } else context.checks.set(conversation, async () => passes);
  },
  answerCheck: (passes: boolean) => (context: Context) => { context.check?.pass(passes); },
  knowNoChannels: () => { native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true }]; },
  knowChannels: () => { knowChannels([{ channelId: STAFF, name: "staff", isPrivate: true }]); },
  settle: async (context: Context) => { await Promise.all(context.flying); },
};

const conversationOf = (sent: { command: string; conversation: string }): Conversation =>
  sent.command === "direct" ? "dm" : sent.conversation === CHANNEL ? "a" : "b";

function keyOf(conversation: Conversation) {
  if (conversation === "dm") return conversationComposer({} as World, PEER).key;
  return channelComposer({} as World, conversation === "a" ? CHANNEL : OTHER_CHANNEL).key;
}

/** The five invariants, after a step. */
function assertInvariants(context: Context, label: string) {
  const kept = keptIntents();
  for (const { requestId, intent } of kept) {
    if (!context.kept.has(requestId)) context.kept.set(requestId, intent?.kind === "space" ? intent.references ?? [] : []);
  }
  // 1. Order per conversation: what is kept and what is sent follow the Enter order.
  for (const conversation of ["a", "b", "dm"] as const) {
    const order = context.entered.filter((entry) => entry.conversation === conversation && entry.outcome !== "rewritten")
      .map((entry) => entry.text);
    const sentTexts = native.sends.filter((sent) => conversationOf(sent) === conversation).map((sent) => sent.text.trim());
    const keptTexts = kept
      .filter(({ intent }) => intent !== null && (intent.kind === "direct" ? conversation === "dm"
        : (intent.channelId === CHANNEL) === (conversation === "a") && conversation !== "dm"))
      .map(({ intent }) => intent!.text.trim());
    const actual = [...sentTexts, ...keptTexts];
    expect(actual, `${label}: order in ${conversation}`).toEqual(order.slice(0, actual.length));
  }
  // 2. Exactly once per request. Two deliberate submissions may have identical bodies.
  const requestIds = native.sends.map((sent) => sent.requestId);
  expect(new Set(requestIds).size, `${label}: one send per request`).toBe(requestIds.length);
  // 3. Every message entered in this session is in its draft, kept on the device, or sent; a message
  //    the device accepted is kept or sent whatever happened since.
  for (const entry of context.entered) {
    const inDraft = entry.session === context.session
      && context.world.drafts.read(keyOf(entry.conversation)).text.includes(entry.text);
    const onDevice = kept.some(({ intent }) => intent?.text.trim() === entry.text &&
      (intent.kind === "direct" ? "dm" : intent.channelId === CHANNEL ? "a" : "b") === entry.conversation);
    const out = native.sends.some((sent) => conversationOf(sent) === entry.conversation && sent.text.trim() === entry.text);
    if (entry.outcome === "sent") expect(onDevice || out, `${label}: "${entry.text}" accepted`).toBe(true);
    else if (entry.session === context.session && entry.outcome !== "rewritten") expect(inDraft || onDevice || out, `${label}: "${entry.text}" held`).toBe(true);
  }
  // 4. Redaction: a private channel's name never goes out without its span.
  for (const sent of native.sends) {
    for (let at = sent.text.indexOf("#staff"); at >= 0; at = sent.text.indexOf("#staff", at + 1)) {
      expect(sent.references.some((reference) => reference.id === STAFF && reference.start === at && reference.end === at + 6),
        `${label}: "#staff" in "${sent.text}" covered`).toBe(true);
    }
  }
  // 5. References persist with the intent: a kept request goes out with every span it was kept with.
  for (const sent of native.sends) {
    for (const reference of context.kept.get(sent.requestId) ?? []) {
      expect(sent.references, `${label}: kept span of "${sent.text}"`).toContainEqual(reference);
    }
  }
}

type Step = [label: string, run: (context: Context) => void | Promise<void>];

const sequences: [name: string, steps: Step[], expected: { sent: string[] }][] = [
  ["identical DMs entered separately survive a restart", [
    ["hold dispatch", context => { context.world = session({ heldAtStart: true }); }],
    ["enter once", enter("dm", "same")],
    ["enter again", enter("dm", "same")],
    ["then another message", enter("dm", "last")],
    ["all three are saved", step.settle],
    ["reload twice", step.restart],
    ["verify receipts", step.restart],
  ], { sent: ["dm:same", "dm:same", "dm:last"] }],
  ["restart mid-send", [
    ["know the channels", step.knowChannels],
    ["enter a private name with no session sending", async (context) => { context.world = session({ heldAtStart: true }); enter("a", "see #staff")(context); }],
    ["the write lands", step.settle],
    ["the app restarts and sends", step.restart],
    ["and restarts again", step.restart],
  ], { sent: ["a:see #staff"] }],
  ["restart while the send command is out", [
    ["the send command does not answer yet", () => { native.sendGate = holdWrites(); native.gate = null; }],
    ["enter hello", enter("a", "hello")],
    ["it is kept and handed to the send command", step.settle],
    ["the app restarts and sends the kept request again", step.restart],
    ["both calls answer", async () => { native.sendGate?.resolve(); native.sendGate = null; }],
    ["and the app restarts once more", step.restart],
  ], { sent: ["a:hello"] }],
  ["slow save and a second Enter", [
    ["writes are slow", step.holdWrites],
    ["enter one", enter("a", "one")],
    ["enter two meanwhile", enter("a", "two")],
    ["the writes land", step.releaseWrites],
    ["all settle", step.settle],
  ], { sent: ["a:one", "a:two"] }],
  ["conversation switch mid-write", [
    ["writes are slow", step.holdWrites],
    ["enter in the first channel", enter("a", "first channel")],
    ["switch and enter in the second", enter("b", "second channel")],
    ["and in a direct conversation", enter("dm", "direct")],
    ["the writes land", step.releaseWrites],
    ["all settle", step.settle],
  ], { sent: ["a:first channel", "b:second channel", "dm:direct"] }],
  ["native commit reported as failed", [
    ["the next write commits and reports failure", step.commitThenFail],
    ["enter hello", enter("a", "hello")],
    ["it is refused", step.settle],
    ["enter it again unchanged", (context) => enterAsIs(context, "a", "hello")],
    ["it settles", step.settle],
    ["the app restarts", step.restart],
  ], { sent: ["a:hello"] }],
  ["channel list not read yet", [
    ["the device lists the private channel; this session has not read it", step.knowNoChannels],
    ["enter a typed private name", enter("a", "ask #staff")],
    ["it settles", step.settle],
  ], { sent: ["a:ask #staff"] }],
  ["blocked message", [
    ["the check is slow", step.checkWith("a", "held")],
    ["enter a blocked message", enter("a", "bad words")],
    ["and a later one, which may not overtake it", (context) => { step.checkWith("a", null)(context); enter("a", "later")(context); }],
    ["the check blocks it", step.answerCheck(false)],
    ["both settle back in the draft", step.settle],
    ["the reader fixes and enters again", (context) => {
      // The reader's own edit replaces the given-back text: it is theirs to drop.
      for (const entry of context.entered) entry.outcome = "rewritten";
      composerOf(context, "a").type("fixed words\nlater");
      enterAsIs(context, "a", "fixed words\nlater");
    }],
    ["it settles", step.settle],
  ], { sent: ["a:fixed words\nlater"] }],
];

describe("the send queue's invariants hold after every step", () => {
  it.each(sequences)("%s", async (_name, steps, expected) => {
    const context: Context = {
      world: session(), session: 0, entered: [], flying: [], gate: null, check: null, checks: new Map(), kept: new Map(),
    };
    for (const [label, run] of steps) {
      await run(context);
      await settle();
      assertInvariants(context, label);
    }
    for (const conversation of ["a", "b", "dm"]) {
      const actual = native.sends.filter(sent => conversationOf(sent) === conversation)
        .map(sent => `${conversation}:${sent.text}`);
      expect(actual).toEqual(expected.sent.filter(sent => sent.startsWith(`${conversation}:`)));
    }
  });
});
