import type { InboxCategory } from "./inboxRegistry";
import type { InboxOutcome } from "./inboxModel";
export function inboxCopy(locale: string) {
  const tr = locale === "tr";
  return {
    title: tr ? "Bildirimler" : "Notifications", empty: tr ? "Yeni bildirim yok" : "No new notifications",
    markAll: tr ? "Tümünü okundu say" : "Mark all read", read: tr ? "Okundu say" : "Mark read",
    recent: tr ? "Son istekler" : "Recent requests", all: tr ? "Tümü" : "All",
    today: tr ? "Bugün" : "Today", earlier: tr ? "Önceki günler" : "Earlier", older: tr ? "Daha eski" : "Older",
    accept: tr ? "Kabul et" : "Accept", decline: tr ? "Reddet" : "Decline", approve: tr ? "Onayla" : "Approve",
    add: tr ? "Ekle" : "Add back", later: tr ? "Şimdi değil" : "Not now", call: tr ? "Geri ara" : "Call back",
    recheck: tr ? "Doğrula" : "Re-check", open: tr ? "Aç" : "Open", now: tr ? "Şimdi" : "Now",
    always: tr ? "Her zaman açık" : "Always on", categories: tr ? "Bildirim türleri" : "Notification categories",
    reactions: tr ? "Mesajlarıma tepkiler" : "Reactions to my messages", voice: tr ? "Arkadaşların sesli etkinliği" : "Friends’ voice activity",
    inviteBackground: tr ? "Uygulama kapalıyken davetleri almak için Mesajlar'ı da açık tut." : "Keep Messages on to receive invites while the app is closed.",
    failed: tr ? "İşlem tamamlanamadı. Yeniden dene." : "Could not finish. Try again.",
    storage: tr ? "Bildirimler bu cihazda kaydedilemedi" : "Notifications could not be saved on this device",
    delivery: tr ? "Teslimat günlüğü" : "Delivery log", diagnostics: tr ? "Tanılama" : "Diagnostics",
    category: (category: InboxCategory) => (tr ? { friends: "Arkadaşlar", spaces: "Space’ler", messages: "Mesajlar", calls: "Aramalar", security: "Güvenlik", backup: "Yedekler", files: "Dosyalar", app: "Uygulama" } : { friends: "Friends", spaces: "Spaces", messages: "Messages", calls: "Calls", security: "Security", backup: "Backups", files: "Files", app: "App" })[category],
    outcome: (outcome: InboxOutcome) => (tr ? { accepted: "Kabul edildi", declined: "Reddedildi", handled: "İşlem tamamlandı", read: "Okundu", returned: "Geri arandı", joined: "Space açıldı", added: "Eklendi", verified: "Doğrulandı", gone: "Artık beklemiyor" } : { accepted: "Accepted", declined: "Declined", handled: "Handled elsewhere", read: "Read", returned: "Called back", joined: "Space opened", added: "Added", verified: "Verified", gone: "No longer waiting" })[outcome],
  };
}
export { registeredInboxTitle as inboxTitle } from "./inboxRegistry";
