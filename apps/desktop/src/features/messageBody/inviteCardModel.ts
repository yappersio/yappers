// What a Space invitation card shows and offers for the state it is in (test round 1, T7). Pure:
// the card asks the backend for the preview (`invitePreviewCache.ts`), this reads the answer.
//
//   notAsked     previews are allowed but nothing was looked up yet: Join, and Load preview beside it
//   waiting      a look is under way: Join can still be pressed; the look never gates it
//   open         the invitation stands: name, members, who is online, the inviter, when it
//                ends; Join
//   member       the reader is in the Space already: its details, and Open
//   expired, revoked, notForYou, invalid
//                the invitation cannot be used: the state, and nothing to press
//   unreachable  nobody could be asked (offline, or the inviter's device is away), or the
//                lookup was refused outright: the state, Join, and Try again beside it
//   needsUpdate  the link's device runs a build without previews: the state and Join; the
//                refusal is remembered, so asking again would answer the same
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

/** What a press on the card asks for: the main button (Join, Open) or the look beside it. */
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
  /** The card's main button, always pressable; null when the invitation cannot be used. Join
   * never waits for a preview. */
  action: "join" | "open" | null;
  /** The look beside it: Load preview, or Try again after a failed or unanswered look. */
  secondary: "load" | "retry" | null;
  /** The backend would not dial this link unasked (M-06): the card says it is a private link. */
  privateLink: boolean;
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
      return { ...NO_DETAILS, tone: "plain", action: "join", secondary: null, privateLink: false };
    case "notAsked":
      return { ...NO_DETAILS, tone: "plain", action: "join", secondary: "load", privateLink: false };
    case "waiting":
      return { ...NO_DETAILS, tone: "waiting", action: "join", secondary: null, privateLink: false };
    case "failed":
      return { ...NO_DETAILS, tone: "unreachable", action: "join", secondary: "retry", privateLink: false };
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
        privateLink: false,
      };
      switch (preview.status) {
        case "open":
          return { ...shown, tone: "open", action: "join", secondary: null };
        case "alreadyMember":
          return { ...shown, tone: "member", action: "open", secondary: null };
        case "unreachable":
          return { ...shown, tone: "unreachable", action: "join", secondary: "retry" };
        case "needsClick":
          return { ...shown, tone: "plain", action: "join", secondary: "load", privateLink: true };
        case "needsUpdate":
          return { ...shown, tone: "needsUpdate", action: "join", secondary: null };
        case "expired":
        case "revoked":
        case "notForYou":
        case "invalid":
          return { ...shown, tone: preview.status, action: null, secondary: null };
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
