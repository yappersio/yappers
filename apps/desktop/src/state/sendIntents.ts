// The send intents this device keeps natively until their messages commit
// (FE-02, `bridge/pendingSendsBridge.ts`): what the queue needs to show a
// pending row and send it again after a restart -- the conversation or the
// channel, the text, the message it answers and, in a channel, the people the
// mention picker picked. The native side keeps them sealed and never reads
// them; this module writes and reads them, refusing anything malformed, and
// plans a restart's hydration: the kept rows of each queue in their order, and
// the ones that do not read, which are dropped.

import type { PendingSendRecord } from "../bridge/pendingSendsBridge";
import type { ComposerReply } from "../features/composer/replyModel";
import type { HydratedSend } from "./sendQueue";

const INTENT_VERSION = 1;
const ACCOUNT_ID = /^[0-9a-f]{64}$/u;
/** The most people one message's mentions tell (as `scopedSendMessage` allows). */
const MAX_MENTIONS = 8;
/** The most references one message carries (hub-core's `CHANNEL_MESSAGE_REFERENCES`). */
const MAX_REFERENCES = 24;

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
}

export type SendIntent = DirectSendIntent | SpaceSendIntent;

/** The intent as the native store keeps it. */
export function encodeSendIntent(intent: SendIntent): string {
  return JSON.stringify({ v: INTENT_VERSION, ...intent });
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

/** An intent `encodeSendIntent` wrote, or null for anything else. */
export function decodeSendIntent(raw: string): SendIntent | null {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) return null;
  const intent = value as Record<string, unknown>;
  if (intent.v !== INTENT_VERSION || typeof intent.text !== "string" || intent.text.length === 0) {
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
    const mentions = intent.mentions;
    if (
      mentions !== undefined &&
      (!Array.isArray(mentions) || mentions.length > MAX_MENTIONS || !mentions.every(isId))
    ) {
      return null;
    }
    const readReferences =
      intent.references === undefined
        ? []
        : Array.isArray(intent.references) && intent.references.length <= MAX_REFERENCES
          ? intent.references.map(readReference)
          : null;
    if (readReferences === null || readReferences.some((reference) => reference === null)) {
      return null;
    }
    const references = (readReferences as SpaceReference[]).filter(
      (reference) => reference.end <= text.length,
    );
    return {
      kind: "space",
      spaceId: intent.spaceId,
      channelId: intent.channelId,
      ...(intent.thread === undefined ? {} : { thread: intent.thread as string }),
      text,
      ...reply,
      ...(mentions === undefined || mentions.length === 0 ? {} : { mentions: [...(mentions as string[])] }),
      ...(references.length === 0 ? {} : { references }),
    };
  }
  return null;
}

/** What a restart puts back, per queue, in the order the rows were written. */
export interface HydrationPlan<DirectTarget, SpaceTarget> {
  direct: HydratedSend<DirectTarget>[];
  space: HydratedSend<SpaceTarget>[];
  /** Kept rows that do not read: dropped, so nothing shows a message it cannot send. */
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
