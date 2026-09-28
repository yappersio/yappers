// Turkish catalog mirror of ../en/spaceAdmin.ts (see that file's own doc).

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const spaceAdminMessages: MessageCatalog["spaceAdmin"] = {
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
  // Invites.
  inviteRecipientLabel: "Arkadaş ya da hesap kimliği",
  inviteRecipientHint: "Bir arkadaş seç ya da birinin 64 karakterlik hesap kimliğini yapıştır.",
  inviteNoFriendsHint: "Henüz kabul edilmiş arkadaşın yok. Birinin 64 karakterlik hesap kimliğini yapıştır.",
  inviteRecipientRequired: "Bir arkadaş seç ya da hesap kimliği yapıştır.",
  inviteShowFriends: "Arkadaşları göster",
  inviteAccountIdGroup: "Hesap kimliği",
  inviteUseAccountId: (value: string) => `${value} davet et`,
  inviteLinkLabel: "Davet bağlantısı",
  cancelInviteTitle: "Bu davet iptal edilsin mi?",
  cancelInviteDetail: "Davet bağlantısı çalışmayı bırakır.",
  // The invite flow (the Space header's Invite, the Space menu, the voice stage).
  inviteDialogDescription: (spaceName: string) => `${spaceName} Space'ine insanları getir.`,
  inviteLinkSection: "Davet kodu paylaş",
  inviteByNameSection: "Bir kişiyi davet et",
  inviteSwitchToLinkDetail:
    "Kod ya da bağlantı paylaşmak için katılımı elinde kod olan herkese aç: onay beklemeden hemen katılırlar. Bunu Space ayarlarından geri alabilirsin.",
  inviteSwitchToLink: "Kodu olan herkese aç ve kod oluştur",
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
    members: "Üyeler",
  },
  ownerLabel: "Sahip",
  membersLoading: "Üyeler yükleniyor…",
  transferLabel: "Yeni sahip",
  transferPlaceholder: "Bir üye seç",
  transferShowAll: "Tüm üyeleri göster",
  transferHint: "Bir şey değişmeden önce iki kez onaylarsın.",
  transferPickRequired: "Listeden bir üye seç.",
  transferNobody: "Bu Space'te devredebileceğin başka kimse yok.",
  backdropLabel: "Arka plan",
  backdropHint: "Yalnızca bu cihazda.",
  avatarHint: "PNG ya da JPEG. Space'teki herkes görür.",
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
  granteeShowAll: "Eklenebilecek herkesi göster",
};
