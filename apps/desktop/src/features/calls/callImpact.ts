// What a destructive action does to the calls around it (test round 1, the last UI step; owner
// 2026-09-29: "a conflicting state either resolves predictably with a notice or asks first").
//
//   - Leaving or deleting a Space ends this device's voice call in it, and the screen share in
//     that call: the room the call stands in is gone. The Space's question says so
//     (`spaceCallLine`), and once the person accepts, the call is ended first (`endSpaceCall`), so
//     the device never keeps a call in a room it left.
//   - Blocking someone, or ending a friendship, ends this device's DM call with them, declines a
//     ring from them, and (for a block) stops the stream they share to this device. The question
//     says so (`personCallLines`), and the call goes with the action (`endPersonCallsAfter`): a
//     block is not held back by a call, it is told when the call would not end.
//
// The ending reuses the call arbiter's (`CallEnder`): the share stops before the call leaves, a
// voice command in flight finishes first, and a call that will not end stops a leave or a
// deletion. What each reads comes in through `CallImpactDeps`, so the tests run it on fakes; the
// defaults are the real stores.

import type { DmCallState } from "../../bridge/dmCallsBridge";
import type { StreamPeer } from "../../bridge/screenShareBridge";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { dmCallWith } from "../messages/calls/dmCallModel";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { voiceSideOf } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { mediaRegistry, mediaKey } from "../screenShare/watchController";

import {
  dmSlotOf,
  ringSlotOf,
  type CallEnder,
  type CallSlot,
  type DmSlot,
  type RingSlot,
  type ShareSide,
  type VoiceSide,
} from "./callArbiter";
import { callArbiter, shareSide, voiceChannelNameOf } from "./callArbiterRuntime";
import { callMessages } from "../../i18n/callMessages";

type CallsText = MessageCatalog["calls"];

/** What the ending reads and does, so a test can stand in for the real stores. */
export interface CallImpactDeps {
  ender: CallEnder;
  voice: VoiceSide;
  share: Pick<ShareSide, "sharing">;
  dm(): DmCallState;
  /** The sharer this device watches, or is reaching. */
  watching(): StreamPeer | null;
  stopWatching(): Promise<void>;
  /** A voice channel's name, `null` while this device does not know it. */
  channelName(spaceId: string, channelId: string): string | null;
}

const productionDeps: CallImpactDeps = {
  ender: callArbiter,
  voice: voiceSideOf(scopedVoiceStore, scopedSpaceQueryStore),
  share: shareSide,
  dm: () => dmCallStore.getState().state,
  watching: () => mediaRegistry.states().find(state =>
    state.track === "screen" && state.phase !== "idle")?.peer ?? null,
  stopWatching: async () => {
    for (const state of mediaRegistry.states()) {
      if (state.track === "screen" && state.peer !== null) {
        await mediaRegistry.want(mediaKey(state.peer, "screen"), null);
      }
    }
  },
  channelName: voiceChannelNameOf,
};

// -- A Space's call ------------------------------------------------------------------------------

/** The voice call this device holds in a Space, and the share it carries. */
export interface SpaceCall {
  spaceId: string;
  channelId: string;
  /** The channel's name, `null` while this device does not know it. */
  channel: string | null;
  /** This device's share is live or starting in the call. */
  sharing: boolean;
}

/** The call `voice` holds in `spaceId`, else `null` (pure). */
export function spaceCallOf(
  voice: ScopedVoiceState | null,
  sharing: boolean,
  spaceId: string,
  channelName: CallImpactDeps["channelName"],
): SpaceCall | null {
  const held = voice?.channel ?? null;
  if (held === null || held.spaceId !== spaceId) return null;
  return {
    spaceId,
    channelId: held.channelId,
    channel: channelName(spaceId, held.channelId),
    sharing,
  };
}

/** What ending `call` ends, in order: the share first, so it ends as the person's own stop. */
export function spaceCallSlots(call: SpaceCall): CallSlot[] {
  const voice: CallSlot = { kind: "voice", spaceId: call.spaceId, channelId: call.channelId };
  return call.sharing ? [{ kind: "share" }, voice] : [voice];
}

/** The sentence a Space's question adds when the person is in a call there (pure). */
export function spaceCallLine(text: CallsText, call: SpaceCall): string {
  return call.sharing ? text.endsCallAndStream(call.channel) : text.endsCall(call.channel);
}

/** The call this device holds in `spaceId` now, else `null`. */
export function heldSpaceCall(
  spaceId: string,
  deps: CallImpactDeps = productionDeps,
): SpaceCall | null {
  return spaceCallOf(deps.voice.read(), deps.share.sharing(), spaceId, deps.channelName);
}

/**
 * The error code of an action that did not go on because the call it had to end first did not end;
 * the Spaces' error words say it (`scopedSpaces.errorMessage`).
 */
export const CALL_NOT_ENDED = "call_not_ended";

/**
 * Ends the call this device holds in `spaceId`, as it is now (it may have ended, or been left,
 * since the question was asked); `false` when it did not end and the action must not go on.
 */
export async function endSpaceCall(
  spaceId: string,
  deps: CallImpactDeps = productionDeps,
): Promise<boolean> {
  const call = heldSpaceCall(spaceId, deps);
  return call === null || deps.ender.end(spaceCallSlots(call), deps.voice);
}

/**
 * `endSpaceCall` for one channel's deletion: the call ends only when it is in that channel, since a
 * call in another channel of the Space goes on.
 */
export async function endChannelCall(
  spaceId: string,
  channelId: string,
  deps: CallImpactDeps = productionDeps,
): Promise<boolean> {
  const call = heldSpaceCall(spaceId, deps);
  if (call === null || call.channelId !== channelId) return true;
  return deps.ender.end(spaceCallSlots(call), deps.voice);
}

// -- A person's calls ----------------------------------------------------------------------------

/** The calls this device has with one person. */
export interface PersonCalls {
  /** The DM call with them: a held call, or a ring from them that has not been answered here. */
  dm: DmSlot | RingSlot | null;
  /** This device watches a stream they share. */
  watching: boolean;
}

/** The calls `dm` and `watching` hold with `accountId` (pure). */
export function personCallsOf(
  dm: DmCallState,
  watching: StreamPeer | null,
  accountId: string,
): PersonCalls {
  const call = dmCallWith(dm, accountId);
  return {
    dm: dmSlotOf(call) ?? ringSlotOf(call),
    watching: watching !== null && watching.accountId === accountId,
  };
}

/**
 * The sentences a question about `name` adds for these calls (pure): the DM call that ends, the
 * ring that is declined, the stream that stops.
 */
export function personCallLines(text: CallsText, name: string, calls: PersonCalls): string[] {
  const lines: string[] = [];
  if (calls.dm?.kind === "dm") lines.push(text.endsCallWith(name));
  if (calls.dm?.kind === "ring") lines.push(text.declinesCallFrom(name));
  if (calls.watching) lines.push(text.stopsWatching(name));
  return lines;
}

/**
 * The calls this device has with `accountId` now. `withStream`: a stream they share counts too (a
 * block stops it; ending a friendship does not touch the Space calls they are in).
 */
export function heldPersonCalls(
  accountId: string,
  withStream: boolean,
  deps: CallImpactDeps = productionDeps,
): PersonCalls {
  return personCallsOf(deps.dm(), withStream ? deps.watching() : null, accountId);
}

/**
 * Ends the calls this device has with `accountId`, as they are now: the stream stops, the DM call
 * is hung up (a ring is declined). `false` when the call did not end in time.
 */
export async function endPersonCalls(
  accountId: string,
  withStream: boolean,
  deps: CallImpactDeps = productionDeps,
): Promise<boolean> {
  const calls = heldPersonCalls(accountId, withStream, deps);
  if (calls.watching) await deps.stopWatching();
  return calls.dm === null || deps.ender.end([calls.dm], deps.voice);
}

/**
 * Ends the calls with `accountId` once the block or the end of the friendship went through. That is
 * not undone when a call would not end, but the person is told, since the call goes on.
 */
export async function endPersonCallsAfter(
  accountId: string,
  withStream: boolean,
  deps: CallImpactDeps = productionDeps,
  tell: (title: string) => void = (title) => void toast.show({ tone: "warning", title }),
  text: () => CallsText = () => callMessages().calls,
): Promise<void> {
  if (!(await endPersonCalls(accountId, withStream, deps))) tell(text().endFailed);
}

/** The sentences for the calls this device has with `accountId` now, for a question about them. */
export function personCallLinesNow(
  text: CallsText,
  name: string,
  accountId: string,
  withStream: boolean,
  deps: CallImpactDeps = productionDeps,
): string[] {
  return personCallLines(text, name, heldPersonCalls(accountId, withStream, deps));
}

/** A question's description with the sentences of what else it ends (pure). */
export function withCallLines(description: string, lines: readonly string[]): string {
  return [description, ...lines].join(" ");
}
