// The send intents this device keeps natively until their messages commit
// (FE-02, `bridge/pendingSendsBridge.ts`): what the queue needs to show a
// pending row and send it again after a restart -- the conversation or the
// channel, the text, the message it answers and, in a channel, the people the
// mention picker picked. The native side keeps them sealed and never reads
// them; this module writes and reads them, and plans a restart's hydration:
// the readable rows of each queue in order, and the ones that do not read.
//
// The writer's output always reads back (G0 finding 5): it checks what the
// reader checks and refuses an intent the reader would refuse, or one past
// the native store's bound, instead of keeping a row nothing can send. Version
// 2 keeps the references compactly -- each target once, each span as three
// numbers -- so a message as long as the composer allows, with the references
// picked in it, fits. Every channel span is kept: a private channel's name is
// redacted by its span (`hub-app`'s `author_text_refs`). Only past the bound
// does the writer leave out person and role spans beyond what one signed
// message carries of each kind (`CHANNEL_MESSAGE_MEMBER_REFS`,
// `CHANNEL_MESSAGE_ROLE_REFS`), which only name; a draft naming more distinct
// channels than the bound holds is refused, never kept unreadable. Version 1
// rows, written by earlier releases, still read.

import type { PendingSendRecord } from "../bridge/pendingSendsBridge";
import type { ComposerReply } from "../features/composer/replyModel";
import type { HydratedSend } from "./sendQueue";

/** The version this writer writes. */
const INTENT_VERSION = 2;
/** The earlier version, whose rows a restart still reads. */
const INTENT_VERSION_1 = 1;
/** The most UTF-8 bytes the native store keeps for one intent (`PENDING_SEND_INTENT_MAX_BYTES`). */
export const PENDING_SEND_INTENT_MAX_BYTES = 64 * 1024;
const ACCOUNT_ID = /^[0-9a-f]{64}$/u;
/** The most people one message's mentions tell (as `scopedSendMessage` allows). */
const MAX_MENTIONS = 8;
/** What one signed message carries of each kind that only names (`hub_core::channel_message_payload`). */
const SIGNED_REFERENCES: Readonly<Record<"member" | "role", number>> = { member: 16, role: 8 };

/** One reference the composer picked; spans are UTF-16 code units of the text. */
export interface SpaceReference {
  start: number;
  end: number;
  kind: "channel" | "member" | "role";
  id: string;
}

export interface DirectSendIntent {
  kind: "direct";
  peerAccountId: string;
  text: string;
  replyTo?: ComposerReply;
}

export interface SpaceSendIntent {
  kind: "space";
  spaceId: string;
  channelId: string;
  /** The thread (its anchor) this message is written into; absent for a channel message. */
  thread?: string;
  text: string;
  replyTo?: ComposerReply;
  mentions?: readonly string[];
  /** #220: the references the composer recorded, spans in UTF-16 units of `text`. */
  references?: readonly SpaceReference[];
  /** Without a check at Enter, unmatched names stay blocked on restart. */
  channelsChecked?: boolean;
}

export type SendIntent = DirectSendIntent | SpaceSendIntent;

const KIND_CODES: Record<SpaceReference["kind"], string> = { channel: "c", member: "m", role: "r" };
const CODE_KINDS: Readonly<Record<string, SpaceReference["kind"]>> = { c: "channel", m: "member", r: "role" };

/** An intent the writer will not keep: the reader would refuse it, or the native store could not hold it. */
export class SendIntentError extends Error {
  constructor(readonly code: "invalid_send_request" | "packet_payload_too_large") {
    super(code);
  }
}

/** The references as version 2 keeps them: each target once (`to`), each span as start, length and target. */
function packReferences(text: string, references: readonly SpaceReference[]): { to: string[]; at: number[] } | null {
  const fitting = references.filter((reference) => readReference(reference) !== null && reference.end <= text.length);
  if (fitting.length === 0) return null;
  const to: string[] = [];
  const index = new Map<string, number>();
  const at: number[] = [];
  for (const reference of fitting) {
    const target = `${KIND_CODES[reference.kind]}${reference.id}`;
    let slot = index.get(target);
    if (slot === undefined) {
      slot = to.length;
      to.push(target);
      index.set(target, slot);
    }
    at.push(reference.start, reference.end - reference.start, slot);
  }
  return { to, at };
}

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/**
 * The intent as the native store keeps it. Throws `SendIntentError` for an intent its reader would
 * refuse (`invalid_send_request`) or one past the store's bound (`packet_payload_too_large`), so
 * nothing is kept that a restart could not send. A reference outside the text is left out (a
 * reader leaves it out too), and so are mentions past the most one message tells; past the bound,
 * person and role spans beyond what one signed message carries of each kind (never a channel's).
 */
export function encodeSendIntent(intent: SendIntent): string {
  if (intent.text.length === 0 || readReply(intent.replyTo) === null) throw new SendIntentError("invalid_send_request");
  const reply = intent.replyTo === undefined ? {} : { replyTo: readReply(intent.replyTo)! };
  let value: Record<string, unknown>;
  if (intent.kind === "direct") {
    if (!isId(intent.peerAccountId)) throw new SendIntentError("invalid_send_request");
    value = { v: INTENT_VERSION, kind: "direct", peerAccountId: intent.peerAccountId, text: intent.text, ...reply };
  } else {
    const mentions = (intent.mentions ?? []).slice(0, MAX_MENTIONS);
    if (
      !isId(intent.spaceId) ||
      !isId(intent.channelId) ||
      (intent.thread !== undefined && !isId(intent.thread)) ||
      !mentions.every(isId)
    ) {
      throw new SendIntentError("invalid_send_request");
    }
    const space = (references: readonly SpaceReference[]) => ({
      v: INTENT_VERSION,
      kind: "space",
      spaceId: intent.spaceId,
      channelId: intent.channelId,
      ...(intent.thread === undefined ? {} : { thread: intent.thread }),
      text: intent.text,
      ...reply,
      ...(mentions.length === 0 ? {} : { mentions }),
      ...withReferences(intent.text, references),
      ...(intent.channelsChecked && { channelsChecked: true }),
    });
    const all = intent.references ?? [];
    const whole = JSON.stringify(space(all));
    if (utf8Bytes(whole) <= PENDING_SEND_INTENT_MAX_BYTES) return whole;
    value = space(signedNames(intent.text, all));
  }
  const encoded = JSON.stringify(value);
  if (utf8Bytes(encoded) > PENDING_SEND_INTENT_MAX_BYTES) throw new SendIntentError("packet_payload_too_large");
  return encoded;
}

function withReferences(text: string, references: readonly SpaceReference[]): { refs?: { to: string[]; at: number[] } } {
  const refs = packReferences(text, references);
  return refs === null ? {} : { refs };
}

/** Every channel span, and the first person and role spans one signed message carries of each. */
function signedNames(text: string, references: readonly SpaceReference[]): SpaceReference[] {
  const left = { ...SIGNED_REFERENCES };
  return references
    .filter((reference) => readReference(reference) !== null && reference.end <= text.length)
    .sort((first, second) => first.start - second.start)
    .filter((reference) => reference.kind === "channel" || left[reference.kind]-- > 0);
}

function isId(value: unknown): value is string {
  return typeof value === "string" && ACCOUNT_ID.test(value);
}

function readReference(value: unknown): SpaceReference | null {
  if (typeof value !== "object" || value === null) return null;
  const reference = value as Record<string, unknown>;
  const { start, end, kind, id } = reference;
  if (
    typeof start !== "number" ||
    typeof end !== "number" ||
    !Number.isInteger(start) ||
    !Number.isInteger(end) ||
    start < 0 ||
    end <= start ||
    (kind !== "channel" && kind !== "member" && kind !== "role") ||
    typeof id !== "string" ||
    id.length === 0
  ) {
    return null;
  }
  return { start, end, kind, id };
}

function readReply(value: unknown): ComposerReply | null | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== "object" || value === null) return null;
  const reply = value as Record<string, unknown>;
  if (
    typeof reply.targetId !== "string" ||
    reply.targetId.length === 0 ||
    typeof reply.authorAccountId !== "string" ||
    typeof reply.authorName !== "string" ||
    typeof reply.own !== "boolean" ||
    typeof reply.excerpt !== "string" ||
    typeof reply.hasAttachments !== "boolean"
  ) {
    return null;
  }
  return {
    targetId: reply.targetId,
    authorAccountId: reply.authorAccountId,
    authorName: reply.authorName,
    own: reply.own,
    excerpt: reply.excerpt,
    hasAttachments: reply.hasAttachments,
  };
}

function readReferencesV1(value: unknown): SpaceReference[] | null {
  if (value === undefined) return [];
  if (!Array.isArray(value)) return null;
  const references = value.map(readReference);
  return references.some((reference) => reference === null) ? null : (references as SpaceReference[]);
}

function unpackReferences(value: unknown): SpaceReference[] | null {
  if (value === undefined) return [];
  if (typeof value !== "object" || value === null) return null;
  const { to, at } = value as Record<string, unknown>;
  if (!Array.isArray(to) || !Array.isArray(at) || at.length === 0 || at.length % 3 !== 0) return null;
  const targets: { kind: SpaceReference["kind"]; id: string }[] = [];
  for (const target of to) {
    if (typeof target !== "string" || target.length < 2) return null;
    const kind = CODE_KINDS[target[0]!];
    if (kind === undefined) return null;
    targets.push({ kind, id: target.slice(1) });
  }
  const references: SpaceReference[] = [];
  for (let index = 0; index < at.length; index += 3) {
    const [start, length, slot] = [at[index], at[index + 1], at[index + 2]];
    if (typeof slot !== "number" || !Number.isInteger(slot) || typeof start !== "number" || typeof length !== "number") {
      return null;
    }
    const target = targets[slot];
    const reference = target === undefined ? null : readReference({ start, end: start + length, ...target });
    if (reference === null) return null;
    references.push(reference);
  }
  return references;
}

/** An intent `encodeSendIntent` wrote (now or in version 1), or null for anything else. */
export function decodeSendIntent(raw: string): SendIntent | null {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) return null;
  const intent = value as Record<string, unknown>;
  if (
    (intent.v !== INTENT_VERSION && intent.v !== INTENT_VERSION_1) ||
    typeof intent.text !== "string" ||
    intent.text.length === 0
  ) {
    return null;
  }
  const text = intent.text;
  const replyTo = readReply(intent.replyTo);
  if (replyTo === null) return null;
  const reply = replyTo === undefined ? {} : { replyTo };
  if (intent.kind === "direct") {
    if (!isId(intent.peerAccountId)) return null;
    return { kind: "direct", peerAccountId: intent.peerAccountId, text, ...reply };
  }
  if (intent.kind === "space") {
    if (!isId(intent.spaceId) || !isId(intent.channelId)) return null;
    if (intent.thread !== undefined && !isId(intent.thread)) return null;
    if (intent.channelsChecked !== undefined && typeof intent.channelsChecked !== "boolean") return null;
    const mentions = intent.mentions;
    if (
      mentions !== undefined &&
      (!Array.isArray(mentions) || mentions.length > MAX_MENTIONS || !mentions.every(isId))
    ) {
      return null;
    }
    // Native authoring needs every picked span for privacy redaction before it limits
    // references by kind in the signed message: none is dropped for their number.
    const readReferences = intent.v === INTENT_VERSION ? unpackReferences(intent.refs) : readReferencesV1(intent.references);
    if (readReferences === null) return null;
    const references = readReferences.filter((reference) => reference.end <= text.length);
    return {
      kind: "space",
      spaceId: intent.spaceId,
      channelId: intent.channelId,
      ...(intent.thread === undefined ? {} : { thread: intent.thread as string }),
      text,
      ...reply,
      ...(mentions === undefined || mentions.length === 0 ? {} : { mentions: [...(mentions as string[])] }),
      ...(references.length === 0 ? {} : { references }),
      ...(intent.channelsChecked && { channelsChecked: true }),
    };
  }
  return null;
}

/** What a restart puts back, per queue, in the order the rows were written. */
export interface HydrationPlan<DirectTarget, SpaceTarget> {
  direct: HydratedSend<DirectTarget>[];
  space: HydratedSend<SpaceTarget>[];
  /**
   * Unreadable seals and unsupported intents are reported as failed and kept
   * for recovery outside the active queues (`features/composer/unreadableSends.ts`).
   */
  unreadable: string[];
}

/**
 * Splits the kept rows into each queue's sends, keeping their order and their
 * state, and skipping a request seen already (pure). `directTarget` and
 * `spaceTarget` build a queue's target from an intent.
 */
export function planHydration<DirectTarget, SpaceTarget>(
  records: readonly PendingSendRecord[],
  directTarget: (intent: DirectSendIntent) => DirectTarget,
  spaceTarget: (intent: SpaceSendIntent) => SpaceTarget,
): HydrationPlan<DirectTarget, SpaceTarget> {
  const plan: HydrationPlan<DirectTarget, SpaceTarget> = { direct: [], space: [], unreadable: [] };
  const seen = new Set<string>();
  for (const record of records) {
    if (seen.has(record.requestId)) continue;
    seen.add(record.requestId);
    const intent = decodeSendIntent(record.intent);
    if (intent === null) {
      plan.unreadable.push(record.requestId);
      continue;
    }
    const kept = {
      requestId: record.requestId,
      text: intent.text,
      createdAtMs: record.createdAtMs,
      state: record.state,
      errorCode: record.state === "failed" ? record.errorCode : null,
    };
    if (intent.kind === "direct") plan.direct.push({ ...kept, target: directTarget(intent) });
    else plan.space.push({ ...kept, target: spaceTarget(intent) });
  }
  return plan;
}
