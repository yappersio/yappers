import { commandErrorCode } from "../../bridge/commandErrors";
import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";
import type { InvitePreviewSession } from "../messageBody/invitePreviewSession";
import { parseInviteInput } from "../shortCodes/shortCode";
import { detectSpaceInviteLinkMessage } from "../messages/messagePresentation";

export interface JoinPreviewState {
  input: string;
  phase: "idle" | "loading" | "ready" | "failed";
  answer: ScopedJoinPreview | null;
  /** Why the last asked-for preview failed (`link_previews_off`, ...); null otherwise. */
  errorCode?: string | null;
}

/** Mirrors `hub_core::limits::MAX_SPACE_MEMBERS`; existing members can still open the Space. */
export const MAX_SPACE_MEMBERS = 5_000;
export function scopedJoinPreviewIsFull(preview: JoinPreviewState): boolean {
  return preview.phase === "ready" && preview.answer?.status === "open" &&
    (preview.answer.details?.memberCount ?? 0) >= MAX_SPACE_MEMBERS;
}

/** Whether a join offers the history window: an open, joinable link whose Space does not hold joiners from their grant. */
export function joinPreviewShowsHistory(preview: JoinPreviewState): boolean {
  const answer = preview.phase === "ready" ? preview.answer : null;
  return answer?.status === "open" && answer.spaceId !== null &&
    answer.details?.admission !== "invite_only" && answer.details?.historyPolicy !== "fromGrant";
}

/** Avoid network work for incomplete codes; the native parser remains authoritative. */
export function joinPreviewInput(value: string): string | null {
  const input = parseInviteInput(value);
  if (input.kind === "empty" || input.kind === "malformed") return null;
  if (input.kind === "code") return input.code;
  const text = input.text;
  if (text.length > 16_384) return null;
  return detectSpaceInviteLinkMessage(text)?.link ?? text;
}

/**
 * One dialog opening. The preview is a p2p look at the link's device, so it loads only when the
 * reader asks for it (`refresh`, the dialog's Load preview and Try again), always as `userAsked`;
 * typing or pasting never dials. Joining never waits for it. Input changes invalidate any look
 * under way at once, before the next React effect.
 */
export function createScopedJoinPreview(session: Pick<InvitePreviewSession, "cache" | "current">, input: string) {
  let state: JoinPreviewState = { input, phase: "idle", answer: null, errorCode: null };
  let active = false, generation = 0;
  const listeners = new Set<() => void>();
  const publish = (next: JoinPreviewState) => { state = next; for (const listener of listeners) listener(); };
  const capture = () => {
    const mine = generation;
    return () => active && mine === generation && session.current();
  };
  async function refresh() {
    const link = joinPreviewInput(state.input);
    if (!active || !session.current() || link === null) return;
    generation += 1;
    const current = capture();
    publish({ ...state, phase: "loading", answer: null, errorCode: null });
    try {
      const answer = await session.cache.load(link, true, true);
      if (current()) publish({ ...state, phase: "ready", answer, errorCode: null });
    } catch (error) {
      if (current()) publish({ ...state, phase: "failed", answer: null, errorCode: commandErrorCode(error) });
    }
  }
  function setInput(value: string) {
    generation += 1;
    publish({ input: value, phase: "idle", answer: null, errorCode: null });
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { active = true; setInput(state.input); },
    stop() { active = false; generation += 1; },
    setInput, refresh, capture,
  };
}
