export const inboxMessages = {
  buddyNotificationBody: "Siz de ekleyin?",
  unread: "Okunmadı",
  approved: "Onaylandı",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Bildirimler",
  empty: "Yeni bildirim yok",
  markAll: "Tümünü okundu say",
  markUnread: "Okunmadı say",
  remove: "Bildirimi kaldır",
  read: "Okundu say",
  recent: "Son istekler",
  all: "Tümü",
  today: "Bugün",
  earlier: "Önceki günler",
  older: "Daha eski",
  accept: "Kabul et",
  decline: "Reddet",
  approve: "Onayla",
  add: "Ekle",
  later: "Şimdi değil",
  call: "Geri ara",
  videoCall: "Görüntülü geri ara",
  recheck: "Doğrula",
  open: "Aç",
  now: "Şimdi",
  always: "Her zaman açık",
  categories: "Bildirim türleri",
  reactions: "Mesajlarıma tepkiler",
  voice: "Arkadaşların sesli etkinliği",
  inviteBackground: "Uygulama kapalıyken davetleri almak için Mesajlar'ı da açık tut.",
  failed: "İşlem tamamlanamadı. Yeniden dene.",
  storage: "Bildirimler bu cihazda kaydedilemedi",
  delivery: "Teslimat günlüğü",
  diagnostics: "Tanılama",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Arkadaşlar",
        spaces: "Space’ler",
        messages: "Mesajlar",
        calls: "Aramalar",
        security: "Güvenlik",
        backup: "Yedekler",
        files: "Dosyalar",
        app: "Uygulama",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Kabul edildi",
        declined: "Reddedildi",
        handled: "İşlem tamamlandı",
        read: "Okundu",
        returned: "Geri arandı",
        joined: "Space açıldı",
        added: "Eklendi",
        verified: "Doğrulandı",
        gone: "Artık beklemiyor",
        dismissed: "Şimdi değil",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Şikayet alındı",
  friendRequest: (a: string) => `${a} arkadaş olmak istiyor`,
  friendAccepted: (a: string) => `${a} artık arkadaşın`,
  messageRequest: (a: string) => `${a} mesaj gönderdi`,
  joinRequest: (a: string) => `${a} katılmak istiyor`,
  joinApproved: "Katılma isteğin onaylandı",
  joinDeclined: "Katılma isteğin reddedildi",
  spaceInvite: (a: string) => `${a} seni davet etti`,
  roleChanged: "Space rolün değişti",
  spaceRemoved: "Space erişimin sona erdi",
  mention: (a: string, n: number) => (n > 1 ? `${n} yeni bahsetme` : `${a} senden bahsetti`),
  reply: (a: string, n: number) => (n > 1 ? `${n} yeni yanıt` : `${a} sana yanıt verdi`),
  roleMention: (a: string, n: number) =>
    n > 1 ? `${n} yeni grup bahsetmesi` : `${a} grubundan bahsetti`,
  directMessage: (a: string, n: number) =>
    n > 1 ? `${a}: ${n} yeni mesaj` : `${a} mesaj gönderdi`,
  channelMessage: (a: string) => `${a} kanala mesaj gönderdi`,
  reaction: (a: string) => (a ? `${a} mesajına tepki verdi` : "Mesajına yeni tepki"),
  missedCall: (a: string) => `${a}: cevapsız arama`,
  missedVideoCall: (a: string) => `${a}: cevapsız görüntülü arama`,
  voiceActivity: (a: string) => `${a} sesli sohbette`,
  screenShare: (a: string) => `${a} ekranını paylaşıyor`,
  deviceAdded: "Hesabına yeni cihaz eklendi",
  deviceRemoved: "Hesabından cihaz kaldırıldı",
  accountRestored: "Hesabın yeni cihazda geri yüklendi",
  buddyPicked: (a: string) => `${a} seni güvenilir arkadaş olarak ekledi`,
  backupStale: "Yedeğini yeniden doğrula",
  backupFound: "Hesabının yedeği bulundu",
  downloadComplete: "İndirme tamamlandı",
  downloadFailed: "İndirme tamamlanamadı",
  updateAvailable: "Güncelleme hazır",
  deliveryDegraded: "Çevrimdışı arkadaşlara teslimat gecikebilir",
};
export const backupBuddyMessages = {
  title: "Güvenilir arkadaş",
  action: "Güvenilir arkadaş yap",
  manage: "Güvenilir arkadaş ayarları",
  add: "Ekle",
  stop: "Kaldır",
  later: "Şimdi değil",
  benefit:
    "Cihazlarını kaybedersen hesabını geri almanı kolaylaştırır. Arkadaşın şifreli yedeğini saklar; içeriğini okuyamaz.",
  enable: "Arkadaş yedekleri de açılacak.",
  confirmTitle: "Güvenilir arkadaş yap",
  stopTitle: "Güvenilir arkadaşını kaldır",
  confirmDescription: (name: string) =>
    `${name}, şifreli yedeğini saklayabilsin. İçeriğini okuyamaz.`,
  stopDescription: "Bu arkadaş artık hesabının yedeğini korumayacak.",
  done: "Güvenilir arkadaşın eklendi",
  stopped: "Güvenilir arkadaş kaldırıldı",
  states: {
    none: "Henüz eklenmedi",
    trusted: "Onay bekleniyor",
    mutual: "Birbirinizi koruyorsunuz",
    verified: "Yedeğin doğrulandı",
  },
  note: "Seni güvenilir arkadaş olarak ekledi — ",
  addBack: "sen de ekle",
  tag: "Güvenilir",
  protected: (n: number) =>
    n ? `Hesabını ${n} arkadaş koruyor` : "Hesabını bir arkadaşın da korusun",
  nudge: "Yedeğin güvende olsun",
  nudgeAction: "Başla",
  choose: "Arkadaş seç",
  notFriend: "Önce arkadaş olun",
  failed: "Güvenilir arkadaş güncellenemedi. Yeniden dene.",
};
