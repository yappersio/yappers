import { inboxMessages as enCopy, inboxTitles as enTitles } from "../../i18n/catalogs/en/inbox";
import { inboxMessages as trCopy, inboxTitles as trTitles } from "../../i18n/catalogs/tr/inbox";
export const INBOX_CATEGORIES = [
  "friends",
  "spaces",
  "messages",
  "calls",
  "security",
  "backup",
  "files",
  "app",
] as const;
export type InboxCategory = (typeof INBOX_CATEGORIES)[number];
type Definition = {
  category: InboxCategory;
  default: boolean;
  os: "on" | "quiet";
  action?: "friend" | "join" | "buddy" | "call" | "recheck" | "report";
  optIn?: "reactions" | "voice";
  followUp?: string;
  prompt?: boolean;
};
/** The catalogue is the sole authority for category, defaults, OS delivery and row actions. */
export const INBOX_KINDS = {
  reportReceived: { category: "spaces", default: true, os: "on", action: "report" },
  friendRequest: { category: "friends", default: true, os: "on", action: "friend" },
  friendAccepted: { category: "friends", default: true, os: "on" },
  messageRequest: {
    category: "friends",
    default: true,
    os: "on",
    followUp: "No stranger-message lane in the current bridge",
  },
  joinRequest: { category: "spaces", default: true, os: "on", action: "join" },
  joinApproved: { category: "spaces", default: true, os: "on" },
  joinDeclined: { category: "spaces", default: true, os: "on" },
  spaceInvite: { category: "spaces", default: true, os: "on" },
  roleChanged: { category: "spaces", default: true, os: "on" },
  spaceRemoved: { category: "spaces", default: true, os: "on" },
  mention: { category: "messages", default: true, os: "on" },
  reply: { category: "messages", default: true, os: "on" },
  roleMention: { category: "messages", default: true, os: "on" },
  directMessage: { category: "messages", default: true, os: "on" },
  channelMessage: { category: "messages", default: true, os: "on" },
  reaction: { category: "messages", default: false, os: "quiet", optIn: "reactions" },
  missedCall: { category: "calls", default: true, os: "on", action: "call" },
  voiceActivity: { category: "calls", default: false, os: "quiet", optIn: "voice" },
  screenShare: { category: "calls", default: false, os: "quiet", optIn: "voice" },
  deviceAdded: { category: "security", default: true, os: "on" },
  deviceRemoved: { category: "security", default: true, os: "on" },
  accountRestored: {
    category: "security",
    default: true,
    os: "on",
    followUp: "Device snapshots do not expose restore-versus-pair provenance",
  },
  buddyPicked: { category: "backup", default: true, os: "on", action: "buddy", prompt: true },
  backupStale: { category: "backup", default: true, os: "on", action: "recheck" },
  backupFound: { category: "backup", default: true, os: "on" },
  downloadComplete: { category: "files", default: true, os: "on" },
  downloadFailed: { category: "files", default: true, os: "on" },
  updateAvailable: { category: "app", default: true, os: "on" },
  deliveryDegraded: { category: "app", default: true, os: "on" },
} as const;
export type InboxKind = keyof typeof INBOX_KINDS;
export const inboxDefinition = (kind: InboxKind): Definition => INBOX_KINDS[kind];
export function registeredInboxTitle(
  kind: InboxKind,
  locale: string,
  actor: string,
  count = 1,
): string {
  const title = (locale === "tr" ? trTitles : enTitles)[kind];
  return typeof title === "function" ? title(actor, count) : title;
}
export function registeredInboxContext(kind: InboxKind, locale: string): string {
  return inboxDefinition(kind).prompt ? (locale === "tr" ? trCopy : enCopy).addBackPrompt : "";
}
export interface InboxPreferences {
  categories: Record<InboxCategory, boolean>;
  reactions: boolean;
  voice: boolean;
}
export const DEFAULT_INBOX_PREFERENCES: InboxPreferences = {
  categories: {
    friends: true,
    spaces: true,
    messages: true,
    calls: true,
    security: true,
    backup: true,
    files: true,
    app: true,
  },
  reactions: false,
  voice: false,
};
export function inboxKindEnabled(kind: InboxKind, preferences: InboxPreferences): boolean {
  const definition = inboxDefinition(kind);
  if (definition.category === "security") return true;
  return (
    preferences.categories[definition.category] &&
    (definition.optIn ? preferences[definition.optIn] : definition.default)
  );
}
/** Local native background adapters receive the same registry decisions as the live webview. */
export function inboxEventGates(preferences: InboxPreferences): Record<InboxKind, boolean> {
  return Object.fromEntries(
    (Object.keys(INBOX_KINDS) as InboxKind[]).map((kind) => [
      kind,
      inboxKindEnabled(kind, preferences),
    ]),
  ) as Record<InboxKind, boolean>;
}
