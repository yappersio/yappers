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

/** How long a typed or pasted code rests before the automatic look goes out. */
export const JOIN_PREVIEW_DEBOUNCE_MS = 400;

/**
 * One dialog opening. The preview is a p2p look at the link's device. Two kinds of look exist:
 * the automatic one (`setAuto(true)`: a pasted or deep-linked code is looked at once it rests for
 * `JOIN_PREVIEW_DEBOUNCE_MS`) is never `userAsked`, so the backend answers needsClick for anything
 * that is not M-06-safe and the dialog offers Load preview; the reader's own `refresh` (Load
 * preview, Try again) is `userAsked`. With the automatic look off (previews off, Private mode)
 * nothing dials by itself. Joining never waits for either. Input changes invalidate any look
 * under way at once, before the next React effect.
 */
export function createScopedJoinPreview(session: Pick<InvitePreviewSession, "cache" | "current">, input: string) {
  let state: JoinPreviewState = { input, phase: "idle", answer: null, errorCode: null };
  let active = false, generation = 0, auto = false, lastAsked = true;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const listeners = new Set<() => void>();
  const publish = (next: JoinPreviewState) => { state = next; for (const listener of listeners) listener(); };
  const capture = () => {
    const mine = generation;
    return () => active && mine === generation && session.current();
  };
  const disarm = () => { if (timer !== null) { clearTimeout(timer); timer = null; } };
  const arm = () => {
    disarm();
    if (!auto || !active || state.phase !== "idle" || joinPreviewInput(state.input) === null) return;
    timer = setTimeout(() => { timer = null; if (state.phase === "idle") void refresh(false); }, JOIN_PREVIEW_DEBOUNCE_MS);
  };
  async function refresh(userAsked = true) {
    const link = joinPreviewInput(state.input);
    if (!active || !session.current() || link === null) return;
    disarm();
    lastAsked = userAsked;
    generation += 1;
    const current = capture();
    publish({ ...state, phase: "loading", answer: null, errorCode: null });
    try {
      const answer = await session.cache.load(link, true, userAsked);
      if (current()) publish({ ...state, phase: "ready", answer, errorCode: null });
    } catch (error) {
      if (current()) publish({ ...state, phase: "failed", answer: null, errorCode: commandErrorCode(error) });
    }
  }
  function setInput(value: string) {
    generation += 1;
    publish({ input: value, phase: "idle", answer: null, errorCode: null });
    arm();
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { active = true; setInput(state.input); },
    stop() { active = false; generation += 1; disarm(); },
    /** Turn the automatic, unasked look on or off (off: previews off, Private mode). */
    setAuto(on: boolean) { auto = on; if (on) arm(); else disarm(); },
    /** Look again the way the last look went (a failure while the network started). */
    retryLast() { return refresh(lastAsked); },
    setInput, refresh, capture,
  };
}
