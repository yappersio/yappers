export const INBOX_CATEGORIES = ["friends", "spaces", "messages", "calls", "security", "backup", "files", "app"] as const;
export type InboxCategory = typeof INBOX_CATEGORIES[number];
type Definition = { category: InboxCategory; default: boolean; os: "on" | "quiet"; action?: "friend" | "join" | "buddy" | "call" | "recheck"; optIn?: "reactions" | "voice"; followUp?: string; prompt?: { en: string; tr: string } };
type Title = string | ((actor: string, count: number) => string);
function entry(definition: Definition, en: Title, tr: Title) { return { ...definition, title: { en, tr } }; }
/** The catalogue is the sole authority for category, defaults, OS delivery and row actions. */
export const INBOX_KINDS = {
  friendRequest: entry({ category: "friends", default: true, os: "on", action: "friend" }, a => `${a} wants to be friends`, a => `${a} arkadaş olmak istiyor`),
  friendAccepted: entry({ category: "friends", default: true, os: "on" }, a => `${a} is now your friend`, a => `${a} artık arkadaşın`),
  messageRequest: entry({ category: "friends", default: true, os: "on", followUp: "No stranger-message lane in the current bridge" }, a => `${a} sent a message request`, a => `${a} mesaj gönderdi`),
  joinRequest: entry({ category: "spaces", default: true, os: "on", action: "join" }, a => `${a} wants to join`, a => `${a} katılmak istiyor`),
  joinApproved: entry({ category: "spaces", default: true, os: "on" }, "Your join request was approved", "Katılma isteğin onaylandı"),
  joinDeclined: entry({ category: "spaces", default: true, os: "on" }, "Your join request was declined", "Katılma isteğin reddedildi"),
  spaceInvite: entry({ category: "spaces", default: true, os: "on" }, a => `${a} invited you`, a => `${a} seni davet etti`),
  roleChanged: entry({ category: "spaces", default: true, os: "on" }, "Your Space role changed", "Space rolün değişti"),
  spaceRemoved: entry({ category: "spaces", default: true, os: "on" }, "Your Space access ended", "Space erişimin sona erdi"),
  mention: entry({ category: "messages", default: true, os: "on" }, (a, n) => n > 1 ? `${n} new mentions` : `${a} mentioned you`, (a, n) => n > 1 ? `${n} yeni bahsetme` : `${a} senden bahsetti`),
  reply: entry({ category: "messages", default: true, os: "on" }, (a, n) => n > 1 ? `${n} new replies` : `${a} replied to you`, (a, n) => n > 1 ? `${n} yeni yanıt` : `${a} sana yanıt verdi`),
  roleMention: entry({ category: "messages", default: true, os: "on" }, (a, n) => n > 1 ? `${n} new group mentions` : `${a} mentioned your group`, (a, n) => n > 1 ? `${n} yeni grup bahsetmesi` : `${a} grubundan bahsetti`),
  directMessage: entry({ category: "messages", default: true, os: "on" }, (a, n) => n > 1 ? `${a}: ${n} new messages` : `${a} sent a message`, (a, n) => n > 1 ? `${a}: ${n} yeni mesaj` : `${a} mesaj gönderdi`),
  channelMessage: entry({ category: "messages", default: true, os: "on" }, a => `${a} posted in the channel`, a => `${a} kanala mesaj gönderdi`),
  reaction: entry({ category: "messages", default: false, os: "quiet", optIn: "reactions" }, a => a ? `${a} reacted to your message` : "A new reaction to your message", a => a ? `${a} mesajına tepki verdi` : "Mesajına yeni tepki"),
  missedCall: entry({ category: "calls", default: true, os: "on", action: "call" }, a => `${a}: missed call`, a => `${a}: cevapsız arama`),
  voiceActivity: entry({ category: "calls", default: false, os: "quiet", optIn: "voice" }, a => `${a} is in voice`, a => `${a} sesli sohbette`),
  screenShare: entry({ category: "calls", default: false, os: "quiet", optIn: "voice" }, a => `${a} is sharing their screen`, a => `${a} ekranını paylaşıyor`),
  deviceAdded: entry({ category: "security", default: true, os: "on" }, "A new device was added to your account", "Hesabına yeni cihaz eklendi"),
  deviceRemoved: entry({ category: "security", default: true, os: "on" }, "A device was removed from your account", "Hesabından cihaz kaldırıldı"),
  accountRestored: entry({ category: "security", default: true, os: "on", followUp: "Device snapshots do not expose restore-versus-pair provenance" }, "Your account was restored on a new device", "Hesabın yeni cihazda geri yüklendi"),
  buddyPicked: entry({ category: "backup", default: true, os: "on", action: "buddy", prompt: { en: "Add them too?", tr: "Siz de ekleyin?" } }, a => `${a} picked you as a backup buddy`, a => `${a} sizi güvenilir arkadaş olarak ekledi`),
  backupStale: entry({ category: "backup", default: true, os: "on", action: "recheck" }, "Re-check your backup", "Yedeğini yeniden doğrula"),
  backupFound: entry({ category: "backup", default: true, os: "on" }, "Your account backup was found", "Hesabının yedeği bulundu"),
  downloadComplete: entry({ category: "files", default: true, os: "on" }, "Download finished", "İndirme tamamlandı"),
  downloadFailed: entry({ category: "files", default: true, os: "on" }, "Download failed", "İndirme tamamlanamadı"),
  updateAvailable: entry({ category: "app", default: true, os: "on" }, "An update is ready", "Güncelleme hazır"),
  deliveryDegraded: entry({ category: "app", default: true, os: "on" }, "Delivery to offline friends may be delayed", "Çevrimdışı arkadaşlara teslimat gecikebilir"),
} as const;
export type InboxKind = keyof typeof INBOX_KINDS;
export const inboxDefinition = (kind: InboxKind): Definition => INBOX_KINDS[kind];
export function registeredInboxTitle(kind: InboxKind, locale: string, actor: string, count = 1): string {
  const title = INBOX_KINDS[kind].title[locale === "tr" ? "tr" : "en"];
  return typeof title === "function" ? title(actor, count) : title;
}
export function registeredInboxContext(kind: InboxKind, locale: string): string {
  return INBOX_KINDS[kind].prompt?.[locale === "tr" ? "tr" : "en"] ?? "";
}
export interface InboxPreferences {
  categories: Record<InboxCategory, boolean>;
  reactions: boolean;
  voice: boolean;
}
export const DEFAULT_INBOX_PREFERENCES: InboxPreferences = {
  categories: { friends: true, spaces: true, messages: true, calls: true, security: true, backup: true, files: true, app: true },
  reactions: false, voice: false,
};
export function inboxKindEnabled(kind: InboxKind, preferences: InboxPreferences): boolean {
  const definition = inboxDefinition(kind);
  if (definition.category === "security") return true;
  return preferences.categories[definition.category] && (definition.optIn ? preferences[definition.optIn] : definition.default);
}
/** Local native background adapters receive the same registry decisions as the live webview. */
export function inboxEventGates(preferences: InboxPreferences): Record<InboxKind, boolean> {
  return Object.fromEntries((Object.keys(INBOX_KINDS) as InboxKind[]).map(kind => [kind, inboxKindEnabled(kind, preferences)])) as Record<InboxKind, boolean>;
}
