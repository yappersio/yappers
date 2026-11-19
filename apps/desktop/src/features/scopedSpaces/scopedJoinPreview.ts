import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";
import type { InvitePreviewSession } from "../messageBody/invitePreviewSession";
import { parseInviteInput } from "../shortCodes/shortCode";
import { detectSpaceInviteLinkMessage } from "../messages/messagePresentation";

export interface JoinPreviewState {
  input: string;
  phase: "idle" | "loading" | "ready" | "failed";
  answer: ScopedJoinPreview | null;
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

/** One dialog opening. Input changes invalidate immediately, before the next React effect. */
export function createScopedJoinPreview(session: Pick<InvitePreviewSession, "cache" | "current">, input: string) {
  let state: JoinPreviewState = { input, phase: "idle", answer: null };
  let active = false, generation = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const listeners = new Set<() => void>();
  const publish = (next: JoinPreviewState) => { state = next; for (const listener of listeners) listener(); };
  const clearTimer = () => { if (timer !== null) clearTimeout(timer); timer = null; };
  const capture = () => {
    const mine = generation;
    return () => active && mine === generation && session.current();
  };
  async function refresh() {
    clearTimer();
    const link = joinPreviewInput(state.input);
    if (!active || !session.current() || link === null) return;
    generation += 1;
    const current = capture();
    publish({ ...state, phase: "loading", answer: null });
    try {
      const answer = await session.cache.load(link, true);
      if (current()) publish({ ...state, phase: "ready", answer });
    } catch {
      if (current()) publish({ ...state, phase: "failed", answer: null });
    }
  }
  function setInput(value: string) {
    clearTimer(); generation += 1;
    const canRead = active && session.current() && joinPreviewInput(value) !== null;
    publish({ input: value, phase: canRead ? "loading" : "idle", answer: null });
    if (canRead) timer = setTimeout(() => void refresh(), 300);
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { active = true; setInput(state.input); },
    stop() { active = false; generation += 1; clearTimer(); },
    setInput, refresh, capture,
  };
}
