// What a Space invitation card shows and offers for the state it is in (test round 1, T7). Pure:
// the card asks the backend for the preview (`invitePreviewCache.ts`), this reads the answer.
//
//   notAsked     previews are allowed but the reader has not asked yet: Load preview is shown
//   waiting      a look is under way: nothing can be pressed until it answers
//   open         the invitation stands: name, members, who is online, the inviter, when it
//                ends; Join
//   member       the reader is in the Space already: its details, and Open
//   expired, revoked, notForYou, invalid
//                the invitation cannot be used: the state, and nothing to press
//   unreachable  nobody could be asked (offline, or the inviter's device is away), or the
//                lookup was refused outright: the state, and Try again
//   needsUpdate  the link's device runs a build without previews: the state, and nothing to
//                press; the refusal is remembered, so asking again would answer the same
//   plain        previews are off: the card says only what kind of link it is, and Join goes
//                to the join screen, which does the asking

import type { ScopedJoinHistoryPolicy, ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

export type InviteCardState =
  | { kind: "plain" }
  | { kind: "notAsked" }
  | { kind: "waiting" }
  | { kind: "answer"; preview: ScopedJoinPreview }
  /** The lookup itself was refused or broke; this is not an answer about the invitation. */
  | { kind: "failed" };

export type InviteCardTone =
  | "plain"
  | "waiting"
  | "open"
  | "member"
  | "expired"
  | "revoked"
  | "notForYou"
  | "invalid"
  | "unreachable"
  | "needsUpdate";

export type InviteCardAction = "join" | "open" | "retry" | "load";

export interface InviteCardFacts {
  tone: InviteCardTone;
  /** The Space's name, or the one the link's device signed into the link; null if neither is known. */
  name: string | null;
  members: number | null;
  /** Null when the answering device does not read presence. */
  online: number | null;
  inviter: string | null;
  expiresAtMs: number | null;
  /** Joining sends a request that a moderator answers. */
  approval: boolean;
  /** `fromGrant` hides the join history line; null when the answer did not say. */
  historyPolicy: ScopedJoinHistoryPolicy | null;
  spaceId: string | null;
  /** What the card's button does; null when nothing can be done. */
  action: InviteCardAction | null;
  /** The button exists but cannot be pressed yet. */
  actionDisabled: boolean;
}

const NO_DETAILS = {
  name: null,
  members: null,
  online: null,
  inviter: null,
  expiresAtMs: null,
  approval: false,
  historyPolicy: null,
  spaceId: null,
} as const;

/** `unnamed` names an unnamed group (only a group answers with an empty name) from its id. */
export function inviteCardFacts(state: InviteCardState, unnamed: (spaceId: string | null) => string = () => ""): InviteCardFacts {
  switch (state.kind) {
    case "plain":
      return { ...NO_DETAILS, tone: "plain", action: "join", actionDisabled: false };
    case "notAsked":
      return { ...NO_DETAILS, tone: "plain", action: "load", actionDisabled: false };
    case "waiting":
      return { ...NO_DETAILS, tone: "waiting", action: "join", actionDisabled: true };
    case "failed":
      return { ...NO_DETAILS, tone: "unreachable", action: "retry", actionDisabled: false };
    case "answer": {
      const { preview } = state;
      const details = preview.details;
      const shown = {
        name: details === null ? preview.hintedName : details.spaceName || unnamed(preview.spaceId),
        members: details?.memberCount ?? null,
        online: details?.onlineCount ?? null,
        inviter: details?.inviterName ?? null,
        expiresAtMs: details?.expiresAtMs ?? null,
        approval: details?.admission === "approval",
        historyPolicy: details?.historyPolicy ?? null,
        spaceId: preview.spaceId,
        actionDisabled: false,
      };
      switch (preview.status) {
        case "open":
          return { ...shown, tone: "open", action: "join" };
        case "alreadyMember":
          return { ...shown, tone: "member", action: "open" };
        case "unreachable":
          return { ...shown, tone: "unreachable", action: "retry" };
        case "needsClick":
          return { ...shown, tone: "plain", action: "load" };
        case "expired":
        case "revoked":
        case "notForYou":
        case "invalid":
        case "needsUpdate":
          return { ...shown, tone: preview.status, action: null };
      }
    }
  }
}

/** "in 5 minutes", "tomorrow", "in 12 days": when an invitation ends, or null once it has. */
export function expiryPhrase(expiresAtMs: number, nowMs: number, localeTag: string): string | null {
  const left = expiresAtMs - nowMs;
  if (left <= 0) return null;
  const format = new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "long" });
  const minutes = Math.ceil(left / 60_000);
  if (minutes < 60) return format.format(minutes, "minute");
  const hours = Math.ceil(left / 3_600_000);
  if (hours < 48) return format.format(hours, "hour");
  return format.format(Math.round(left / 86_400_000), "day");
}
