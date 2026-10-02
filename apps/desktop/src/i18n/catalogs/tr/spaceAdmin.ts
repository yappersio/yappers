// Turkish catalog mirror of ../en/spaceAdmin.ts (see that file's own doc).

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const spaceAdminMessages: MessageCatalog["spaceAdmin"] = {
  moderationLog: {
    title: "Moderasyon günlüğü",
    description: "Bu cihazda bulunan kayıtlar. Sayfalar farklı kayıt gruplarını gösterir; daha yeni kayıtlar sonraki sayfalarda görünebilir. Adlar günceldir; zamanları yazarlar bildirir.",
    refresh: "Yenile",
    loading: "Yerel kayıtlar okunuyor…",
    unavailable: "Mevcut erişiminizle moderasyon geçmişi görüntülenemiyor.",
    failed: "Moderasyon geçmişi okunamadı.",
    emptyPage: "Bu sayfada görünür kayıt yok.",
    partial: "Geçmişin yalnızca bir bölümü gösteriliyor. Başka kayıtlar olabilir veya bu cihazda bunları göstermek için gereken kanıt ya da erişim bulunmayabilir.",
    next: "Sonraki kayıtlar",
    captured: "Bu cihazda okunma zamanı",
    authorTime: "Yazarın bildirdiği zaman",
    account: "Hesap",
    targetAccount: "Hedef hesap",
    channel: "Kanal",
    targetRecord: "Hedef kayıt kimliği",
    role: "Rol",
    record: "Kayıt kimliği",
    statuses: {
      effective: "Etkili",
      without_effect: "Etkisiz",
      held: "Bekletiliyor"
    },
    reasons: {
      rules_without_effect: "Geçerli kurallar bu kaydı etkisiz kılıyor.",
      awaiting_evidence: "Gerekli kanıtlar bulunana kadar bekletiliyor.",
      invalid_target: "Hedef, bu işlemin kurallarını karşılamıyor."
    },
    actions: {
      message_deleted: "Mesaj silme",
      member_kicked: "Üye çıkarma",
      member_banned: "Üye yasaklama",
      member_unbanned: "Üye yasağını kaldırma",
      space_updated: "Space ayarı değişikliği",
      space_archived: "Space arşiv değişikliği",
      channel_created: "Kanal oluşturma",
      channel_updated: "Kanal ayarı değişikliği",
      channel_archived: "Kanal arşiv değişikliği",
      channel_access_changed: "Kanal erişimi değişikliği",
      category_created: "Kategori oluşturma",
      category_updated: "Kategori değişikliği",
      category_archived: "Kategori arşiv değişikliği",
      role_created: "Rol oluşturma",
      role_updated: "Rol değişikliği",
      role_deleted: "Rol silme",
      role_assigned: "Rol atama",
      role_unassigned: "Rol kaldırma",
      admin_appointed: "Admin atama",
      admin_removed: "Admin kaldırma",
      ownership_transferred: "Sahiplik devri",
      word_filter_changed: "Kelime filtresi değişikliği"
    },
    count: (count: number) => `Bu sayfada ${count} kayıt`,
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Üyeler",
  hereNowTitle: "Şu an burada",
  peersTitle: "Eşler",
  spaceKicker: "Space",
  membersCount: (total: number) => `${total} üye`,
  totalCount: (total: number) => `toplam ${total}`,
  onlineOf: (online: number, total: number) => `${online} / ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} çevrimiçi · toplam ${total}`,
  ofTotalOnline: (total: number) => `/ ${total} çevrimiçi`,
  onlineCaps: "Çevrimiçi",
  membersCaps: "Üye",
  sections: {
    all: "Üyeler",
    online: "Çevrimiçi",
    hereNow: "Şu an burada",
    away: "Uzakta",
    offline: "Çevrimdışı",
    direct: "Doğrudan",
    relayed: "Aktarıcı üzerinden",
    reachable: "Çevrimiçi",
  },
  // Rows: what presence proved, and this device's path.
  you: "Sen",
  youSuffix: "(sen)",
  youTag: "Sen",
  thisDevice: "Bu cihaz",
  thisDeviceHidden: "Bu cihaz · durum gizli",
  online: "Çevrimiçi",
  offline: "Çevrimdışı",
  lastSeen: (ago: string) => `Son görülme ${ago}`,
  lastSeenNow: "Az önce görüldü",
  pathDirect: "doğrudan",
  pathRelayed: "aktarıcı üzerinden",
  linkDirect: "Doğrudan",
  linkRelay: "Aktarıcı",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Üye bul",
  findClose: "Aramayı kapat",
  findClear: "Temizle",
  findPlaceholder: "Ad",
  findNone: "Bu adda bir üye yok.",
  onlyYou: "Burada yalnızca sen varsın. Space menüsünden kişi davet et.",
  moderationUnavailable: "Üye işlemleri kullanılamıyor",
  // Feet.
  offlineCount: (count: number) => `${count} çevrimdışı`,
  offlineReach: "Döndüklerinde mesajlar onlara ulaşır",
  showAll: (total: number) => `${total} üyenin tümünü göster`,
  showHereNow: "Burada olanları göster",
  endToEnd: "Uçtan uca şifreli",
  spaceIdLabel: "Space kimliği",
  linkedPeers: (count: number) => (count === 0 ? "Şu an canlı bağlantı yok" : `${count} eşle bağlı`),
  directCount: (count: number) => `${count} doğrudan`,
  relayedCount: (count: number) => `${count} aktarıcı üzerinden`,
  shelfNote: (direct: number, relayed: number) =>
    direct + relayed === 0
      ? "Mesajlar üyelerin cihazlarında, uçtan uca şifreli durur ve buluştuğunuzda eşitlenir."
      : `${direct} doğrudan, ${relayed} aktarıcı üzerinden. Mesajlar üyelerin cihazlarında, uçtan uca şifreli durur.`,
  relayBrand: "Relay",
  waitingForPeers: "Eşler bekleniyor.",
  waitingForPeersDetail: (space: string) =>
    `${space} içinden şu an kimseye ulaşılamıyor. Yazdığın her şey bu cihazda tutulur ve biri çevrimiçi olunca eşitlenir.`,
  // Moderation.
  banTypePrompt: (name: string) => `Yasaklamak için ${name} yaz.`,
  // The invite dialog's share section under Invite only (`ScopedJoinPolicyControls`).
  inviteSwitchToLinkDetail:
    "Kod ya da bağlantı paylaşmak için katılımı elinde kod olan herkese aç: onay beklemeden hemen katılırlar. Bunu Space ayarlarından geri alabilirsin.",
  inviteSwitchToLink: "Kodla katılıma aç",
  inviteSwitchingToLink: "Bağlantıyla katılım açılıyor…",
  inviteLinkNeedsManager: "Bu Space'i yöneten biri kod ya da bağlantıyla katılıma izin verebilir.",
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Kategoriler",
    joining: "Katılım",
    requests: "Katılma istekleri",
    history: "Geçmiş",
    roles: "Roller",
    moderation: "Denetim",
    members: "Üyeler",
  },
  ownerLabel: "Sahip",
  membersLoading: "Üyeler yükleniyor…",
  transferLabel: "Yeni sahip",
  transferPlaceholder: "Bir üye seç",
  transferShowAll: "Tümünü göster",
  transferHint: "Bir şey değişmeden önce iki kez onaylarsın.",
  transferPickRequired: "Listeden bir üye seç.",
  transferNobody: "Bu Space'te devredebileceğin başka kimse yok.",
  backdropLabel: "Arka plan",
  backdropHint: "Yalnızca bu cihazda.",
  removeAvatarTitle: "Space görseli kaldırılsın mı?",
  removeAvatarDetail: "Herkes onun yerine Space'in üretilmiş resmini görür.",
  categoriesCount: (count: number) => `${count} kategori`,
  renameCategoryTitle: "Kategoriyi yeniden adlandır",
  renameCategoryAction: (name: string) => `${name} kategorisini yeniden adlandır`,
  archiveCategoryAction: (name: string) => `${name} kategorisini arşivle`,
  archiveCategoryTitle: (name: string) => `${name} kategorisi arşivlensin mi?`,
  archiveCategoryDetail: "Kategori bu Space'teki herkes için kalkar. Kanalları ve mesajları kalır.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca adıyla davet ettiğin kişiler katılabilir.";
      case "approval":
        return "Katılma bağlantısı olan herkes isteyebilir; her isteği sen onaylarsın.";
      case "open":
        return "Katılma bağlantısı olan herkes hemen katılır.";
    }
  },
  joinLinkLabel: "Katılma bağlantısı",
  // Channel settings.
  granteeKinds: { everyone: "herkes", role: "rol", member: "üye" },
  granteeShowAll: "Tümünü göster",
};
