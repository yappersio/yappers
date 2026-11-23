import { enCatalog } from "../../i18n/catalogs/en";
import { loadedCatalog } from "../../i18n/catalogs/loadCatalog";
import type { Locale } from "../../i18n/locale";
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
  action?: "friend" | "join" | "buddy" | "call" | "recheck" | "invite" | "report";
  optIn?: "reactions" | "voice";
  followUp?: string;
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
  spaceInvite: { category: "spaces", default: true, os: "on", action: "invite" },
  roleChanged: { category: "spaces", default: true, os: "on" },
  ownershipOffered: { category: "spaces", default: true, os: "on" },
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
  historyRequest: { category: "messages", default: true, os: "on" },
  historyRequestedElsewhere: { category: "security", default: true, os: "on" },
  deviceAdded: { category: "security", default: true, os: "on" },
  deviceRemoved: { category: "security", default: true, os: "on" },
  accountRestored: {
    category: "security",
    default: true,
    os: "on",
    followUp: "Device snapshots do not expose restore-versus-pair provenance",
  },
  buddyPicked: { category: "backup", default: true, os: "on", action: "buddy" },
  backupStale: { category: "backup", default: true, os: "on", action: "recheck" },
  backupFound: { category: "backup", default: true, os: "on" },
  downloadComplete: { category: "files", default: true, os: "on" },
  downloadFailed: { category: "files", default: true, os: "on" },
  updateAvailable: { category: "app", default: true, os: "on" },
  deliveryDegraded: { category: "app", default: true, os: "on" },
  oldDataReminder: { category: "app", default: true, os: "quiet" },
} as const;
export type InboxKind = keyof typeof INBOX_KINDS;
export const inboxDefinition = (kind: InboxKind): Definition => INBOX_KINDS[kind];
export function registeredInboxTitle(
  kind: InboxKind,
  locale: Locale,
  actor: string,
  count = 1,
  video = false,
): string {
  const titles = (loadedCatalog(locale) ?? enCatalog).inboxTitles;
  if (kind === "missedCall" && video) {
    return titles.missedVideoCall(actor);
  }
  const title = titles[kind];
  return typeof title === "function" ? title(actor, count) : title;
}
export interface InboxTitleParts {
  before: string;
  actor: string;
  after: string;
  text: string;
}

/** Split the catalogue interpolation marker, never a substring of a person's name. */
export function inboxTitleParts(
  kind: InboxKind,
  locale: Locale,
  actor: string,
  count = 1,
  video = false,
): InboxTitleParts {
  const marker = "\uFFFC";
  const template = registeredInboxTitle(kind, locale, marker, count, video);
  const [before, after] = template.split(marker);
  if (after === undefined) return { before: template, actor: "", after: "", text: template };
  return { before, actor, after, text: `${before}${actor}${after}` };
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
