import { inboxCopy } from "./inboxCopy";
import { inboxDefinition, type InboxKind } from "./inboxRegistry";
import type { InboxOutcome } from "./inboxModel";
import type { Locale } from "../../i18n/locale";

export type InboxActionIcon = "check" | "close" | "phone" | "video" | "shield" | "arrow";
export interface InboxActionPresentation {
  icon: InboxActionIcon;
  label: string;
}

/**
 * Call back keeps a missed video call's kind where this device has a camera; `false` makes every
 * call back a voice call.
 */
export const CALL_BACK_KEEPS_VIDEO = true;
export const callBackVideo = (missedVideo: boolean, cameraAvailable: boolean): boolean =>
  missedVideo && cameraAvailable && CALL_BACK_KEEPS_VIDEO;

/** One action/wording table for all row renderers and languages. */
export function inboxRowActions(
  kind: InboxKind, outcome: InboxOutcome | null, locale: Locale, videoCallBack = false,
) {
  const action = inboxDefinition(kind).action;
  const text = inboxCopy(locale);
  const table: Record<NonNullable<typeof action>, InboxActionPresentation> = {
    friend: { icon: "check", label: text.accept },
    join: { icon: "check", label: text.approve },
    buddy: { icon: "check", label: text.accept },
    call: videoCallBack
      ? { icon: "video", label: text.videoCall } : { icon: "phone", label: text.call },
    recheck: { icon: "shield", label: text.recheck },
    invite: { icon: "arrow", label: text.open },
    report: { icon: "arrow", label: text.open },
  };
  const primary = action && !outcome ? table[action] : undefined;
  const secondary: InboxActionPresentation | undefined = primary
    && (action === "friend" || action === "join" || action === "buddy")
    ? { icon: "close", label: text.decline }
    : undefined;
  return { action, primary, secondary };
}

export interface InboxMetaPart {
  kind: "context" | "outcome" | "time";
  text: string;
}

export function inboxMetaLine(
  context: string,
  outcome: InboxOutcome | null,
  time: string,
  locale: Locale,
): InboxMetaPart[] {
  if (outcome && outcome !== "read") {
    const resolved: InboxMetaPart = { kind: "outcome", text: inboxCopy(locale).outcome(outcome) };
    return context
      ? [{ kind: "context", text: context }, resolved]
      : [resolved, { kind: "time", text: time }];
  }
  return context
    ? [{ kind: "context", text: context }, { kind: "time", text: time }]
    : [{ kind: "time", text: time }];
}

export function inboxRelativeTime(at: number, now: number, locale: Locale, localeTag: string) {
  const minutes = Math.max(0, Math.floor((now - at) / 60_000));
  if (!minutes) return inboxCopy(locale).now;
  const amount = minutes < 60 ? minutes : minutes < 1440
    ? Math.floor(minutes / 60) : Math.floor(minutes / 1440);
  const unit = minutes < 60 ? "minute" : minutes < 1440 ? "hour" : "day";
  return new Intl.RelativeTimeFormat(localeTag, { numeric: "auto", style: "short" })
    .format(-amount, unit);
}

export function inboxRemovalNeighbour<T>(rows: readonly T[], index: number): T | undefined {
  return rows[index + 1] ?? rows[index - 1];
}
