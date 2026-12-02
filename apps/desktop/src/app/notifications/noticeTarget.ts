// What a system notification opens when it is clicked (test round 1, T5 follow-up). A watcher
// names the conversation its notice tells of; the desktop keeps the target beside the notification
// as opaque text (`src-tauri/src/system_notification.rs`) and gives it back with the click, which
// arrives from outside the page: the text is checked again before it moves the window anywhere.
// The desktop hears a click where the platform reports one (Windows); elsewhere the target is
// dropped and a click only does what the system does.
// A Yapp reminder's target (2026-11-29) also names the Yapp instance (`yapp`) the chat opens.

/** The conversation a notification tells of. */
export type NoticeTarget =
  | { kind: "channel"; spaceId: string; channelId: string; thread?: string; yapp?: string }
  | { kind: "direct"; peerAccountId: string; yapp?: string }
  /** A person who asked to be a friend, or who accepted: the People page shows them. */
  | { kind: "person"; accountId: string };

/** Private OS history identity; independent of the visible/clickable locked notice. */
export interface NotificationHistory {
  accountId: string;
  target: Exclude<NoticeTarget, { kind: "person" }>;
}

/** The longest an id is taken to be: the backend's are 64 hex characters. */
const MAX_ID_CHARS = 128;

/** The longest target text the desktop keeps (`MAX_TARGET_BYTES` there). */
export const MAX_TARGET_TEXT_CHARS = 1_024;

function isId(value: unknown): value is string {
  return (
    typeof value === "string" && value.length <= MAX_ID_CHARS && /^[0-9A-Za-z_.:-]+$/u.test(value)
  );
}

/** The text the desktop keeps for `target`. */
export function encodeNoticeTarget(target: NoticeTarget): string {
  return JSON.stringify(target);
}

/** The target `text` names, or `null` for anything the app did not write. */
export function parseNoticeTarget(text: unknown): NoticeTarget | null {
  if (typeof text !== "string" || text.length > MAX_TARGET_TEXT_CHARS) return null;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const fields = value as Record<string, unknown>;
  switch (fields.kind) {
    case "channel":
      if (fields.thread !== undefined && !isId(fields.thread)) return null;
      if (fields.yapp !== undefined && !isId(fields.yapp)) return null;
      return isId(fields.spaceId) && isId(fields.channelId)
        ? {
            kind: "channel",
            spaceId: fields.spaceId,
            channelId: fields.channelId,
            ...(fields.thread === undefined ? {} : { thread: fields.thread }),
            ...(fields.yapp === undefined ? {} : { yapp: fields.yapp }),
          }
        : null;
    case "direct":
      if (fields.yapp !== undefined && !isId(fields.yapp)) return null;
      return isId(fields.peerAccountId)
        ? {
            kind: "direct",
            peerAccountId: fields.peerAccountId,
            ...(fields.yapp === undefined ? {} : { yapp: fields.yapp }),
          }
        : null;
    case "person":
      return isId(fields.accountId) ? { kind: "person", accountId: fields.accountId } : null;
    default:
      return null;
  }
}
