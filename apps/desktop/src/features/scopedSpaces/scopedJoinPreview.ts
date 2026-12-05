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

/** How long a typed or pasted code rests before the look goes out. */
export const JOIN_PREVIEW_DEBOUNCE_MS = 300;

/**
 * One dialog opening. The preview is a p2p look at the link's device. Whatever the reader types,
 * pastes, scans or opens by deep link into the dialog is the reader asking: it is looked at once
 * it parses and rests for `JOIN_PREVIEW_DEBOUNCE_MS`, as `userAsked`, dialing the same way joining
 * would (joining reveals the same to the host). A link merely seen in a chat message never goes
 * through here; its card keeps the unasked rules. Joining never waits for the look. Input changes
 * invalidate any look under way at once, before the next React effect.
 */
export function createScopedJoinPreview(session: Pick<InvitePreviewSession, "cache" | "current">, input: string) {
  let state: JoinPreviewState = { input, phase: "idle", answer: null, errorCode: null };
  let active = false, generation = 0;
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
    if (!active || state.phase !== "idle" || joinPreviewInput(state.input) === null) return;
    timer = setTimeout(() => { timer = null; if (state.phase === "idle") void refresh(); }, JOIN_PREVIEW_DEBOUNCE_MS);
  };
  async function refresh() {
    const link = joinPreviewInput(state.input);
    if (!active || !session.current() || link === null) return;
    disarm();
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
    arm();
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start() { active = true; setInput(state.input); },
    stop() { active = false; generation += 1; disarm(); },
    setInput, refresh, capture,
  };
}
