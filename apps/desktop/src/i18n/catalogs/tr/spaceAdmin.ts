// Turkish catalog mirror of ../en/spaceAdmin.ts (see that file's own doc).

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const spaceAdminMessages: MessageCatalog["spaceAdmin"] = {
  moderationLog: {
    title: "Moderasyon günlüğü",
    description: "Bu cihazdaki kayıtlar. Daha yeni kayıtlar sonraki sayfalarda olabilir. Adlar güncel; zamanı kaydı yazan bildirir.",
    refresh: "Yenile",
    loading: "Kayıtlar yükleniyor…",
    unavailable: "Moderasyon geçmişini görme iznin yok.",
    failed: "Moderasyon geçmişi yüklenemedi.",
    emptyPage: "Bu sayfada görünür kayıt yok.",
    partial: "Geçmişin yalnızca bir kısmı gösteriliyor. Başka kayıtlar da olabilir.",
    stale: "Yeni kayıtlar gelmiş olabilir. Baştan görmek için “Yenile”ye bas.",
    next: "Sonraki kayıtlar",
    captured: "Bu cihaza geliş zamanı",
    authorTime: "Kaydı yazanın bildirdiği zaman",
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
      awaiting_evidence: "Eksik bilgiler gelene kadar bekletiliyor.",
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
      admin_appointed: "Yönetici atama",
      admin_removed: "Yöneticilikten çıkarma",
      ownership_transferred: "Sahiplik devri",
      word_filter_changed: "Kelime filtresi değişikliği",
      member_purged: "Üye mesajlarını silme",
      content_pruned: "Eski mesajları silme",
      slow_mode_set: "Yavaş mod değişikliği",
      new_member_wait_set: "Yeni üye beklemesi değişikliği"
    },
    count: (count: number) => `Bu sayfada ${count} kayıt`,
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Üyeler",
  hereNowTitle: "Şu an burada",
  peersTitle: "Bağlantılar",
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
    relayed: "Sunucu üzerinden",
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
  pathRelayed: "sunucu üzerinden",
  linkDirect: "Doğrudan",
  linkRelay: "Sunucu",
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
  offlineReach: "Döndüklerinde mesajları alırlar",
  showAll: (total: number) => (total === 1 ? "1 üyeyi göster" : `${total} üyenin tümünü göster`),
  showHereNow: "Burada olanları göster",
  endToEnd: "Uçtan uca şifreli",
  spaceIdLabel: "Space kimliği",
  linkedPeers: (count: number) => (count === 0 ? "Şu an canlı bağlantı yok" : `${count} kişiye bağlı`),
  directCount: (count: number) => `${count} doğrudan`,
  relayedCount: (count: number) => `${count} sunucu üzerinden`,
  shelfNote: (direct: number, relayed: number) =>
    `${direct} doğrudan, ${relayed} sunucu üzerinden.`,
  waitingForPeers: "Üyeler bekleniyor.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `${space} içinden şu an kimseye ulaşılamıyor.` : "Şu an kimseye ulaşılamıyor.",
  // Moderation.
  banTypePrompt: (name: string) => `Yasaklamak için ${name} yaz.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Kategoriler",
    joining: "Katılım",
    requests: "Katılma istekleri",
    history: "Geçmiş",
    roles: "Roller",
    moderation: "Moderasyon",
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
  removeAvatarDetail: "Herkes onun yerine Space'in hazır simgesini görür.",
  categoriesCount: (count: number) => `${count} kategori`,
  renameCategoryTitle: "Kategoriyi yeniden adlandır",
  renameCategoryAction: (name: string) => `${name} kategorisini yeniden adlandır`,
  archiveCategoryAction: (name: string) => `${name} kategorisini arşivle`,
  archiveCategoryTitle: (name: string) => `${name} kategorisi arşivlensin mi?`,
  archiveCategoryDetail: "Kategori herkes için kalkar. Kanalları ve mesajları kalır.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca adıyla davet ettiğin kişiler katılabilir.";
      case "approval":
        return "Katılma bağlantısı olan herkes istek gönderebilir; sen onaylarsın.";
      case "open":
        return "Katılma bağlantısı olan herkes hemen katılır.";
    }
  },
  joinLinkLabel: "Katılma bağlantısı",
  // Channel settings.
  granteeKinds: { everyone: "herkes", role: "rol", member: "üye" },
  granteeShowAll: "Tümünü göster",
};
