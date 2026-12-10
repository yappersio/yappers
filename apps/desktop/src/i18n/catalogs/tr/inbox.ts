export const inboxMessages = {
  buddyNotificationBody: "Sen de ekler misin?",
  unread: "Okunmamış",
  approved: "Onaylandı",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Bildirimler",
  empty: "Yeni bildirim yok",
  markAll: "Tümünü okundu say",
  markUnread: "Okunmadı say",
  remove: "Bildirimi kaldır",
  read: "Okundu say",
  today: "Bugün",
  earlier: "Önceki günler",
  older: "Daha eski",
  allNotifications: "Tüm bildirimler",
  accept: "Kabul et",
  decline: "Reddet",
  approve: "Onayla",
  call: "Geri ara",
  videoCall: "Görüntülü geri ara",
  recheck: "Yeniden doğrula",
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
  messageRequest: (a: string) => `${a} mesaj isteği gönderdi`,
  joinRequest: (a: string) => `${a} katılmak istiyor`,
  joinApproved: "Katılma isteğin onaylandı",
  joinDeclined: "Katılma isteğin reddedildi",
  spaceInvite: (a: string) => `${a} seni davet etti`,
  roleChanged: "Space rolün değişti",
  ownershipOffered: (a: string) => (a ? `${a} sana sahiplik teklif etti` : "Sana sahiplik teklif edildi"),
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
  historyRequest: (a: string) => `${a} sohbet geçmişini istiyor`,
  historyRequestedElsewhere: (a: string) => `${a} ile sohbet geçmişi başka bir cihazdan istendi`,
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
  oldDataReminder: "Eski verilerin hâlâ bu cihazda",
};
export const backupBuddyMessages = {
  title: "Güvenilir arkadaş",
  action: (name: string) => `${name} güvenilir arkadaş olsun`,
  actionShort: "Güvenilir arkadaş yap",
  manage: "Güvenilir arkadaş ayarları",
  stop: "Kaldır",
  benefit:
    "Birbirinizin şifreli yedeğini tutarsınız; biriniz diğerinden geri yükleyebilir.",
  enable: "Arkadaş yedekleri de açılacak.",
  stopTitle: "Güvenilir arkadaşını kaldır",
  stopDescription: "Bu arkadaş artık güvenilir arkadaşın olmayacak.",
  done: "Güvenilir arkadaşın eklendi",
  stopped: "Güvenilir arkadaş kaldırıldı",
  alreadyKnown: "Bu değişiklik zaten geçerliydi.",
  stale: "Daha yeni bir güven ifadesi zaten geçerli. Yenileyip yeniden dene.",
  states: {
    none: (name: string) => `${name} henüz güvenilir arkadaşın değil`,
    requested: (name: string) => `${name} seninle güvenilir arkadaş olmak istiyor`,
    trusted: (name: string) => `${name} seni de güvenilir arkadaş olarak eklemeli`,
    mutual: (name: string) => `${name} yedeğini saklayacak; henüz denetlenmedi`,
    verified: (name: string) => `${name} yedeğini saklıyor, doğrulandı`,
  },
  addBack: "Sen de ekle",
  tagWaiting: "Onların onayı bekleniyor",
  tag: "Güvenilir",
  protectedBy: (names: string) => `${names} seni koruyor`,
  youProtect: (names: string) => `${names} senin koruman altında`,
  nudge: "Bir arkadaşınla yedekle",
  nudgeAction: "Kur",
  notFriend: "Önce arkadaş ol",
  failed: "Güvenilir arkadaş güncellenemedi. Yeniden dene.",
};
