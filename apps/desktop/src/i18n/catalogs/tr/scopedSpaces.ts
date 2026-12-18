import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/scopedSpaces.ts (see that file's own
// top-of-module doc for exactly which backend calls can return each
// `errorMessage` code). Kept structurally identical -- one switch shared by
// both the closed `ScopedErrorCode` set and the local client-side
// `scoped_avatar_*` validation codes, plus the legacy picker/selection codes
// and the `space_authority_unavailable` / `state_unavailable` /
// `backend_unavailable` / `device_unlock_failed` codes reachable from the
// same calls.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type { MessageCatalog } from "../../types";




export const scopedSpacesMessages: MessageCatalog["scopedSpaces"] = {
  relays: {
    title: "Space aktarma sunucuları",
    priority: "Kendi bağlantı ayarların önceliklidir.",
    change: "Değiştir", view: "Görüntüle",
    server: (position: number) => `${position}. sunucu`,
    connected: "Bağlı",
    connecting: "Bağlanıyor",
    unreachable: "Ulaşılamıyor",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Space aktarma sunucuları güncellendi.",
    none: "Bu Space için sunucu seçilmedi.",
    invalid: "Yol içermeyen, birbirinden farklı en fazla üç HTTPS sunucu adresi gir.",
    clearTitle: "Sunucular temizlensin mi?",
    clearDescription: "Yalnızca bu Space'in sunucu tercihleri temizlenecek.",
    trust: "Space sunucusuna güven",
    trustHint: "Bu Space'i hızlandırabilir. Onsuz da çalışır.",
    trustChanged: "Space sunucusu değişti. Yeniden güvenilsin mi?",
    trustFailed: "Seçimin kaydedilmedi. Tekrar dene.",
  },
  railTitle: "Space'ler",
  railLoading: "Space'ler yükleniyor…",
  railEmptyTitle: "Henüz Space yok",
  railEmptyDescription:
    "Arkadaşlarınla konuşmak için bir Space oluştur.",
  railErrorTitle: "Space'ler kullanılamıyor",
  ownerBadge: "Sahip",

  dashboardTitle: "Space'lerin",
  dashboardSort: "Space'leri sırala",
  dashboardSortActivity: "Son etkinlik",
  dashboardSortName: "Ad",
  dashboardSortUnread: "Önce okunmayanlar",
  dashboardSortDock: "Kenar çubuğu sırası",
  dashboardNavSpaces: "Son etkinliğe göre Space'ler",
  dashboardUnreadTitle: "Okunmayanlar ve bahsetmeler",
  dashboardVoiceTitle: "Canlı ses",
  dashboardRecentTitle: "Son kanallar",
  dashboardChannelsEmpty: "Kullanılabilir metin kanalı yok.",
  dashboardNoUnread: "Her şey güncel.",
  dashboardNoVoice: "Canlı ses kanalı yok.",
  dashboardLoading: "Space etkinliği yükleniyor…",
  dashboardRefreshFailed: "Space etkinliği yenilenemedi.",
  directoryOverflowTitle: "Space dizini dolu",
  directoryOverflow: (count: number) =>
    `Hesabın Space dizini dolu olduğu için ${count} Space listelenmiyor. Yeniden listelemek için bir Space'ten ayrıl.`,
  dashboardUnknown: "Henüz bilinmiyor",
  dashboardOnlineUnknown: "Çevrimiçi sayısı bilinmiyor",
  dashboardNoActivity: "Son etkinlik bilgisi yok",
  dashboardActivity: (when: string) => `Son etkinlik ${when}`,
  dashboardMembers: (_count:number,formatted:string) => `${formatted} üye`,
  dashboardOnline: (count: string) => `${count} çevrimiçi`,
  dashboardMentions: (_count:number,formatted:string) => `${formatted} bahsetme`,
  dashboardMentionsAtLeast: (_count:number,formatted:string) => `En az ${formatted} bahsetme`,
  dashboardMentionsPartial: "Bazı bahsetmeler görünmeyebilir.",
  dashboardChannelInSpace: (channel: string, space: string) => `${space} içindeki ${channel}`,
  dashboardVoicePeople:(_count:number,formatted:string)=>`${formatted} kişi`,
  dashboardVoiceEmpty:"Kimse yok",
  dashboardPeopleMore: (count: string) => `+${count} kişi daha`,
  dashboardChannelsMore: (count: string) => `+${count} kanal daha`,
  dashboardVoiceMore: (count: string) => `+${count} ses odası daha`,

  createSpace: "Space oluştur",
  createSpaceDialogTitle: "Bir Space oluştur",
  spaceNameLabel: "Space adı",
  spaceNameRequired: "Bir Space adı gir.",

  sidebarLoading: "Kanallar yükleniyor…",
  sidebarErrorTitle: "Kanallar kullanılamıyor",
  sidebarEmpty: "Başlamak için bir metin ya da ses kanalı oluştur.",
  uncategorisedChannels: "Kanallar",
  selectChannelPrompt: "Mesajlarını görmek için bir kanal seç.",

  createChannel: "Kanal oluştur",
  createChannelDialogTitle: "Bir kanal oluştur",
  channelNameLabel: "Kanal adı",
  channelNameRequired: "Bir kanal adı gir.",

  create: "Oluştur",
  creating: "Oluşturuluyor…",
  cancel: "Vazgeç",
  retry: "Tekrar dene",

  invalidLinkTitle: "Bu bağlantı geçerli değil.",
  invalidLinkDescription:
    "Bu bağlantıdaki Space ya da kanal bu cihazda yok.",
  backToSpaces: "Space'lere dön",

  timelineLoading: "Mesajlar yükleniyor…",
  timelineErrorTitle: "Mesajlar kullanılamıyor",
  catchingUpLine: "Bu kanal Space üyelerinden alınıyor.",
  timelineLabel: (channelName: string) => `${channelName} kanalındaki mesajlar`,
  loadOlder: "Eskileri yükle",
  loadingOlder: "Daha eski mesajlar yükleniyor…",
  loadingNewer: "Daha yeni mesajlar yükleniyor…",

  editedMarker: "(düzenlendi)",
  arrivedAfterRemoval: "çıkarıldıktan sonra geldi",
  // Space'in çift tiki (plan dilimi M07e2, sahip kararı 57): mesajın
  // okunduğu anlamına asla gelmez.
  messageSent: "Gönderildi",
  messageDelivered: "Teslim edildi",
  deletedMessage: "Mesaj silindi",
  keyPendingMessage: "Mesajın açılması bekleniyor…",
  // #168: kilitli mesajlar dizisinin ilk mesajındaki (?).
  keyPendingTipLabel: "Kilitli mesajlar hakkında",
  keyPendingTipNote:
    "Bu mesajın anahtarı diğer üyelerden alınıyor. Birkaç dakika sürebilir, kendiliğinden açılır.",
  contentPendingMessage: "Mesaj içeriği hâlâ indiriliyor…",
  malformedMessage: "Bu mesaj görüntülenemedi.",
  emptyMessageContent: "(içerik yok)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Kaydet…",
  attachmentSaving: "Kaydediliyor…",
  attachmentSaved: (destination: string) => `${destination} konumuna kaydedildi`,
  attachmentDownload: "İndir",
  attachmentPending: "Bekleniyor…",
  attachmentUnavailable: "Kullanılamıyor",
  attachmentWaitingHolder: "Bu dosyayı tutan biri çevrimiçi olunca inecek",
  attachmentPaused: (received: string, total: string) => `Duraklatıldı, ${received} / ${total}`,
  attachmentRetrying: (received: string, total: string) => `Yeniden deneniyor, ${received} / ${total}`,
  attachmentRetryingShort: "Yeniden deneniyor",
  attachmentRetry: "Yeniden dene",
  attachmentWaitSenderOffline: "Gönderen çevrimdışı. Döndüğünde iner",
  attachmentWaitNetworkOffline: "Çevrimdışısın. Bağlantın gelince devam eder",
  attachmentWaitNoHolder: "Bu dosyayı tutan kimseye ulaşılamadı. Kendiliğinden yeniden dener",
  attachmentRetryStillWaiting: "İndirilecek kimse yok hâlâ. Kendiliğinden denemeye devam ediyor",
  attachmentRetryNothing: "Yeniden denenecek bir şey yok: bu indirme artık beklemiyor",
  attachmentHeld: "Bekletiliyor",
  attachmentNewcomerHeld: "Yeni üyelerin bu tür dosyaları bir süre bekletilir",
  attachmentCancelWait: "İndirmeyi iptal et",

  editMessage: "Mesajı düzenle",
  deleteMessage: "Mesajı sil",
  saveEdit: "Kaydet",
  cancelEdit: "Düzenlemeden vazgeç",
  deleting: "Siliniyor…",

  composerPlaceholder: (channelName: string) => `#${channelName} kanalına mesaj yaz`,
  send: "Gönder",
  sending: "Gönderiliyor…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Dosya ekle",

  unreadCount: (display: string) => `${display} okunmamış`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Mesajlarda ara",
  searchClose: "Kapat",
  searchQueryPlaceholder: (channelName: string) => `#${channelName} içinde ara`,
  searching: "Aranıyor…",
  searchPrompt: "Bu kanalın mesajlarında ara.",
  searchResultsEmpty: (query: string) => `“${query}” ile eşleşen mesaj yok.`,
  searchResultsErrorTitle: "Sonuçlar yüklenemedi",
  searchResultsLabel: (channelName: string) =>
    `${channelName} kanalındaki arama sonuçları`,
  searchMore: "Daha fazla sonuç",
  searchPrevious: "Daha yeni sonuçlar",
  searchLoadingMore: "Daha fazla sonuç yükleniyor…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Aranacak bir şey yaz.";
      case "too_long":
        return "Arama çok uzun.";
      case "control_characters":
        return "Özel karakterleri kaldır.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Üyeler",
  memberPanelTitle: "Üyeler",
  memberPanelLoading: "Üyeler yükleniyor…",
  memberPanelErrorTitle: "Üyeler kullanılamıyor",
  memberPanelEmpty: "Henüz üye yok.",
  closePanel: "Paneli kapat",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `${name} için üye işlemleri`,
  removeMember: "Space'ten çıkar",
  removeMemberTitle: (name: string) => `${name} bu Space'ten çıkarılsın mı?`,
  removeMemberDetail:
    "Kanallara erişimi biter. Yeni bir davetle tekrar katılabilir.",
  banMember: "Yasakla",
  banMemberTitle: (name: string) => `${name} yasaklansın mı?`,
  banMemberDetail:
    "Kanallara erişimi biter; yasak kalkana kadar tekrar katılamaz.",
  leaveSpace: "Space'ten ayrıl",
  leaveSpaceTitle: "Bu Space'ten ayrılmak istiyor musun?",
  leaveSpaceDetail:
    "Kanallara erişimin biter. Ancak yeni bir davetle tekrar katılabilirsin.",
  leaveSpaceGone: "Artık bu Space'te değilsin.",
  memberGone: (name: string) => `${name} artık bu Space'te değil.`,
  bannedHeading: "Yasaklılar",
  unbanMember: "Yasağı kaldır",
  unbanMemberLabel: (name: string) => `${name} için yasağı kaldır`,
  bansSearchLabel: "Yasaklılarda ara",
  bansSearchPlaceholder: "İsme göre ara",
  bansUnknownPerson: "İsim bilinmiyor",
  bansEmpty: "Yasaklı kimse yok.",
  bansNoMatch: "Bu isimde yasaklı yok.",
  bansLoading: "Yasaklılar yükleniyor",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `${date}, ${by} yasakladı` : date !== null ? `${date} yasaklandı` : by !== null ? `${by} yasakladı` : "Yasaklı",
  unbanTitle: (name: string) => `${name} için yasak kaldırılsın mı?`,
  unbanDetail: "Yeni bir davetle Space'e yeniden katılabilir.",
  unbanned: (name: string) => `${name} için yasak kaldırıldı.`,
  spaceDepartedNotice: (name: string) => `Artık ${name} adlı Space'in üyesi değilsin.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Son mesajlarını sil",
  deleteRecentMessagesTitle: (name: string) => `${name} kişisinin mesajları silinsin mi?`,
  deleteRecentMessagesDetail:
    "Ekleri ve tepkileriyle birlikte herkes için silinir. Geri alınamaz.",
  deleteMessagesConfirm: "Mesajları sil",
  purgeWindowLabel: "Silinecek mesajlar",
  banPurgeLabel: "Mesajlarını da sil",
  purgeWindows: {
    none: "Hiçbirini silme",
    hour: "Son 1 saat",
    day: "Son 24 saat",
    week: "Son 7 gün",
    all: "Tümü",
  },
  purgeCounting: "Sayılıyor…",
  purgeCount: (_count: number, formatted: string) => `Bu cihazda en az ${formatted} mesaj.`,
  modifiedClientNote: "Değiştirilmiş bir uygulama kopyasını tutabilir.",
  pruneHeading: "Eski mesajlar",
  pruneHint: "Yer açmak için tüm kanallardaki eski mesajları sil.",
  pruneOpen: "Eski mesajları sil…",
  pruneTitle: "Eski mesajlar silinsin mi?",
  pruneDetail:
    "Bundan eski mesajlar ekleriyle birlikte herkes için kaybolur. Bu geri alınamaz.",
  pruneAgeLabel: "Şundan eski",
  pruneAges: { month: "30 gün", quarter: "90 gün", half: "6 ay", year: "1 yıl" },
  pruneKeepPinned: "Sabitlenmiş mesajları tut",
  pruneCount: (messages: string, attachments: string, oldest: string) =>
    `Bu cihazda en az ${messages} mesaj ve ${attachments} ek; en eskisi ${oldest} tarihli.`,
  pruneNothing: "Bu cihazda o kadar eski bir şey yok.",
  pruneTypePrompt: (space: string) => `Onaylamak için ${space} yaz`,
  slowModeLabel: "Yavaş mod",
  slowModeHint: "Üyelerin mesajlar arasında ne kadar bekleyeceği.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Kapalı"
      : seconds < 60
        ? `${seconds} sn`
        : seconds < 3_600
          ? `${seconds / 60} dk`
          : `${seconds / 3_600} sa`,
  newMemberWaitLabel: "Yeni üye beklemesi",
  newMemberWaitHint:
    "Yeni üyelerin yazmak için beklediği süre. İlk gün bağlantı, dosya ve bahsetme sınırlı.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Kapalı" : `${minutes} dakika`),
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Hata kodu:") ? reason : `Kaydedilmedi. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes} dk ${seconds} sn` : `${seconds} sn`,
  composerTooFast: (wait: string) => `Çok hızlı mesaj gönderiyorsun. ${wait} bekle.`,
  composerSlowModeWait: (wait: string) => `Yavaş mod. ${wait} sonra tekrar gönderebilirsin.`,
  composerNewMemberWait: (wait: string) => `Yeni üyeler yazmadan önce bekler: ${wait} kaldı.`,
  composerSlowModeOn: (interval: string) => `Yavaş mod: ${interval}`,
  // #56: yeni üye beklemesi olan bir Space'te yeni üyenin ilk günü, göndermeden önce söylenir.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} sa` : `${left.value} dk`),
  composerNewcomer: (left: string) => `Yeni üyesin: bağlantı, dosya ve fazla bahsetme ${left} sonra açılır`,
  composerNewcomerLink: (left: string) => `Bağlantılar ${left} sonra açılır. Göndermek için bağlantıyı kaldır.`,
  composerNewcomerMentions: (left: string) => `${left} boyunca en fazla 3 bahsetme. Göndermek için bazılarını kaldır.`,
  attachNewcomer: (left: string) => `Dosyalar ${left} sonra açılır`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Zaman aşımı",
  timeoutMemberTitle: (name: string) => `${name} için zaman aşımı uygulansın mı?`,
  timeoutMemberDetail: "Bitene kadar bu Space'te mesaj gönderemez. İstersen erken bitirebilirsin.",
  timeoutDurationLabel: "Süre",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 saniye";
      case 300_000:
        return "5 dakika";
      case 600_000:
        return "10 dakika";
      case 3_600_000:
        return "1 saat";
      case 86_400_000:
        return "1 gün";
      case 604_800_000:
        return "1 hafta";
      default:
        return `${Math.round(durationMs / 60_000)} dakika`;
    }
  },
  timeoutRemove: "Zaman aşımını kaldır",
  timeoutRemoved: (name: string) => `${name} yine mesaj gönderebilir.`,
  timeoutFailed: (name: string) => `${name} için zaman aşımı değiştirilemedi`,
  memberTimedOut: (name: string) => `${name} zaman aşımında.`,
  timedOutBadge: (left: string) => `Zaman aşımı · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "gün", hour: "sa", minute: "dk", second: "sn" }[left.unit]}`,
  composerTimedOut: (until: string) => `Zaman aşımındasın. Bitiş: ${until}`,
  composerOnboardingPending: "Yazmak için karşılamayı bitir",
  selectMembers: "Üyeleri seç",
  selectMembersDone: "Seçimi bitir",
  selectionCount: (count: number) => `${count} seçili`,
  selectMemberLabel: (name: string) => `${name} seç`,
  massRemove: "Çıkar",
  massRemoveTitle: (count: number) => `${count} üye bu Space'ten çıkarılsın mı?`,
  massBanTitle: (count: number) => `${count} üye yasaklansın mı?`,
  massRemoveConfirm: (count: number) => `${count} üyeyi çıkar`,
  massBanConfirm: (count: number) => `${count} üyeyi yasakla`,
  massRemoved: (count: number) => `${count} üye çıkarıldı.`,
  massBanned: (count: number) => `${count} üye yasaklandı.`,
  massSkippedLine: (total: number, details: string) => `${total} atlandı. ${details}`,
  massSkipReasons: {
    notAllowed: "İzin yok",
    privileged: "Yöneticiler ve moderatörler",
    notMember: "Artık üye değil",
    alreadyBanned: "Zaten yasaklı",
  },
  raidLabel: "Yeni katılanları yasakla",
  raidHint: "Bu süre içinde katılan herkesi yasakla. Baskın sırasında işe yarar.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Son ${minutes} dakika` : minutes === 60 ? "Son 1 saat" : `Son ${minutes / 60} saat`,
  raidAction: "Yasakla…",
  raidNone: "O sürede kimse katılmadı.",
  raidBanTitle: (count: number) => `Yakın zamanda katılan ${count} kişi yasaklansın mı?`,
  lockdownLabel: "Kilit modu",
  lockdownHint: "Açıkken yeni katılımların hepsi reddedilir.",
  joinRateLabel: "Katılım sınırı",
  joinRateHint: "Sınırı aşan katılımlar onay bekler.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Kapalı" : `${joins} katılım`),
  joinRateWindowLabel: "Sınır süresi",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 saat" : minutes === 1 ? "1 dakika" : `${minutes} dakika`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Yönetici",
  memberRolesLabel: (name: string) => `${name} için roller`,
  moreRoles: (names: string) => `Diğer roller: ${names}`,
  memberMenuLabel: "Üye işlemleri",
  memberRolesMenu: "Roller",
  memberRoleFailed: (roleName: string) => `${roleName} rolü değiştirilemedi`,
  manageRoles: "Rolleri yönet",
  manageRolesLabel: (name: string) => `${name} için rolleri yönet`,
  memberRolesEmpty: "Henüz rol yok. Space ayarlarından rol oluştur.",
  roleAssignTitle: (name: string, role: string) => `${role} rolü ${name} kişisine verilsin mi?`,
  roleAssignDetail: (role: string) => `${role} rolünün taşıdığı her izni alır.`,
  roleAssignConfirm: "Rolü ver",
  roleRemoveTitle: (name: string, role: string) => `${role} rolü ${name} kişisinden alınsın mı?`,
  roleRemoveDetail: (role: string) => `${role} rolünün taşıdığı her izni kaybeder.`,
  roleRemoveConfirm: "Rolü al",
  roleNotGrantableHint: "Sahip olmadığın bir izin içeriyor.",
  roleUpdating: "Kaydediliyor…",
  makeAdmin: "Yönetici yap",
  makeAdminTitle: (name: string) => `${name} yönetici yapılsın mı?`,
  makeAdminDetail:
    "Yöneticiler her izne sahiptir. Onları yalnızca sen çıkarabilirsin.",
  removeAdmin: "Yöneticilikten çıkar",
  removeAdminTitle: (name: string) => `${name} yöneticilikten çıkarılsın mı?`,
  removeAdminDetail:
    "Yalnızca rollerinden ve Space'in varsayılan izinlerinden gelenler kalır.",
  memberMessage: "Mesaj",
  memberAddFriend: "Arkadaş ekle",
  memberAddFriendSending: "İstek gönderiliyor…",
  memberBlock: "Engelle…",
  memberUnblock: "Engeli kaldır…",
  memberRemoveFriend: "Arkadaşlıktan çıkar…",
  // Ownership offer (ADR 0063).
  offerOwnership: "Sahiplik teklif et",
  offerOwnershipEllipsis: "Sahiplik teklif et…",
  offerOwnershipTitle: (space: string, name: string) => `${space}, ${name} kişisine teklif edilsin mi?`,
  offerOwnershipDetail: (_name: string) =>
    `Kabul ederse sahip olur. O zamana kadar sahip sen kalırsın; kabul edince sahiplik haklarını kaybedersin ve yönetici yetkini kaldırabilir.`,
  offerInviteWarning:
    "Kabul ettikten sonra, kişi davet etme iznin yoksa oluşturduğun davet bağlantıları ve kodlar çalışmayı durdurur.",
  offerContinue: "Devam et",
  offerConfirmTitle: (space: string) => `${space} sahipliği teklif edilsin mi?`,
  offerConfirmDetail: (name: string) => `${name} kabul edene kadar hiçbir şey değişmez.`,
  offerTypeBefore: (_kind: "space" | "owner") => "Teklif etmek için",
  offerTypeAfter: (kind: "space" | "owner") => (kind === "space" ? "adını yaz." : "yaz."),
  offerDone: (name: string, space: string) => `${space}, ${name} kişisine teklif edildi.`,
  offerRejected: "Bu Space'i yalnızca sahibi teklif edebilir, o da yalnızca başka bir üyeye.",
  memberNoLongerMember: (name: string) => `${name} artık bu Space'in üyesi değil.`,
  offerSelf: "Space'i kendine teklif edemezsin.",
  offerStale: "Bu Space'in sahipliği bu arada değişti.",
  offeredToWaiting: (name: string) => `${name} kişisine teklif edildi: kabul etmesi bekleniyor`,
  offerWithdraw: "Geri çek",
  offerWithdrawn: "Sahiplik teklifi geri çekildi.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner}, sana ${space} sahipliğini teklif etti`,
  ownershipAccept: "Sahipliği kabul et",
  ownershipAcceptTitle: (space: string) => `${space} sahipliği kabul edilsin mi?`,
  ownershipAcceptDetail:
    "Sahiplik şimdi el değiştirir. Tek başına geri veremezsin.",
  ownershipAccepted: (space: string) => `${space} artık sana ait.`,
  ownershipDecline: "Reddet",
  ownershipDeclined: "Sahiplik teklifi reddedildi.",
  rolesLoading: "Roller yükleniyor…",
  rolesEmpty: "Henüz rol yok.",
  createRole: "Rol oluştur",
  createRoleTitle: "Bir rol oluştur",
  editRoleLabel: (name: string) => `${name} rolünü düzenle`,
  editRoleTitle: (name: string) => `${name} rolünü düzenle`,
  deleteRole: "Sil",
  deleteRoleLabel: (name: string) => `${name} rolünü sil`,
  deleteRoleTitle: (name: string) => `${name} rolü silinsin mi?`,
  deleteRoleDetail: "Bu role sahip herkes rolün izinlerini kaybeder. Bu geri alınamaz.",
  roleNameLabel: "Rol adı",
  roleNameRequired: "Bir rol adı gir.",
  roleNameInvalid: "Daha kısa, özel karakter içermeyen bir ad kullan.",
  roleMemberCount: (count: number) => `${count} üye`,
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "İzin yok";
    const named = labels.join(", ");
    return more > 0 ? `${named} ve ${more} izin daha` : named;
  },
  permissionNotHeldHint: "Bu izne sahip değilsin, bu yüzden veremezsin.",
  roleAllPermissions: "Tüm izinler",
  roleAllPermissionsDetail: "Tüm izinleri seçer. Yöneticiyi yalnızca Space sahibi atayabilir.",
  roleMaskRestrictedTitle: "Rol kaydedilemiyor",
  roleMaskRestricted: "Kaydetmek için sahip olmadığın seçili izinleri kaldır veya bu izinlere sahip birinden yardım iste.",
  roleAllPermissionsNotHeld: "Bu kısayolu kullanmak için tüm izinlere sahip olmalısın.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "Genel";
      case "voice":
        return "Ses";
      case "moderation":
        return "Moderasyon";
      case "management":
        return "Yönetim";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Tepki ekle";
      case "attach_files":
        return "Dosya ekle";
      case "view_channel":
        return "Kanalları görüntüle";
      case "send_message":
        return "Mesaj gönder";
      case "join_voice":
        return "Ses kanallarına katıl";
      case "speak":
        return "Konuş";
      case "stream":
        return "Yayın aç";
      case "use_soundboard":
        return "Ses panelini kullan";
      case "delete_others_messages":
        return "Başkalarının mesajlarını sil";
      case "kick":
        return "Üyeleri çıkar";
      case "ban":
        return "Üyeleri yasakla";
      case "unban":
        return "Yasakları kaldır";
      case "invite":
        return "Kişi davet et";
      case "install_app":
        return "Uygulama yükle";
      case "manage_channels":
        return "Kanalları yönet";
      case "manage_expressions":
        return "İfadeleri yönet";
      case "manage_roles":
        return "Rolleri yönet";
      case "manage_sounds":
        return "Sesleri yönet";
      case "manage_space":
        return "Space'i yönet";
      case "mirror_space":
        return "Bu Space'i aynala";
      case "edit_info":
        return "Space bilgilerini düzenle";
      case "moderate_members":
        return "Üyelere zaman aşımı uygula";
      case "moderate_messages":
        return "Mesajları denetle";
      case "pin_messages":
        return "Mesajları sabitle";
      case "create_threads":
        return "Konu başlat";
      case "send_in_threads":
        return "Konularda yaz";
      case "manage_threads":
        return "Konuları yönet";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Özel kanal",
  channelGranteesLegend: "Kimler okuyup yazabilir",
  granteeEveryone: "Herkes",
  granteeDeletedRole: "Silinmiş rol",
  granteeYou: (name: string) => `${name} (sen)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Okuma ve yazma" : "Yalnızca okuma",
  readOnlyChannelNote: "Bu kanalı okuyabilirsin ama mesaj gönderemezsin.",
  channelSettings: "Kanal ayarları",
  channelSettingsTitle: (channelName: string) => `#${channelName} ayarları`,
  channelAccessHeading: "Erişim",
  channelAccessLoading: "Erişim yükleniyor…",
  channelAccessPrivateNote:
    "Özel: bu kanalı yalnızca buradakiler, sahip ve yöneticiler okuyabilir.",
  channelAccessOpenNote: "Bu kanalı her üye okuyabilir.",
  revokeAccess: "Kaldır",
  revokeAccessLabel: (name: string) => `${name} için erişimi kaldır`,
  revokeAccessTitle: (name: string) => `${name} için erişim kaldırılsın mı?`,
  revokeAccessDetail:
    "Başka bir izni, rolü ya da yöneticiliği yoksa bu kanalı artık okuyamaz.",
  addAccessHeading: "Erişim ekle",
  addAccessGranteeLabel: "Üye ya da rol",
  addAccessGranteePlaceholder: "Kimi ekleyeceğini seç…",
  addAccessGranteeRequired: "Bir üye ya da rol seç.",
  addAccessModeLabel: "İzin",
  addAccess: "Ekle",
  addAccessNoneLeft: "Eklenebilecek herkesin zaten erişimi var.",
  addAccessRule: "Kural ekle",
  editAccessLabel: (name: string) => `${name} i\u00e7in eri\u015fimi d\u00fczenle`,
  editAccessTitle: (name: string) => `${name} i\u00e7in eri\u015fim`,
  saveAccess: "Kaydet",
  editAccessNeedsAnotherGrant: "Bu kuralı düzenlemeden önce kendin için başka bir erişim kuralı bırak.",
  addAccessHistoryLabel: "Önceki mesajları görebilir",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "İzinler",
  channelPermissionsLoading: "İzinler yükleniyor…",
  channelPermissionsEmpty: "Kural yok. Üyeler burada Space'in izinlerini kullanır.",
  addPermissionRuleHeading: "İzin kuralı ekle",
  permissionRuleTargetLabel: "Rol ya da herkes",
  permissionRuleTargetRequired: "Bir rol ya da herkes seç.",
  editPermissionRuleLabel: (name: string) => `${name} için izinleri düzenle`,
  editPermissionRuleTitle: (name: string) => `${name} için izinler`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Varsayılan";
      case "allow":
        return "İzin ver";
      case "deny":
        return "Reddet";
    }
  },
  permissionRuleAllowed: (labels: string) => `İzin: ${labels}`,
  permissionRuleDenied: (labels: string) => `Yasak: ${labels}`,
  removePermissionRule: "Kaldır",
  removePermissionRuleLabel: (name: string) => `${name} için kuralı kaldır`,
  removePermissionRuleTitle: (name: string) => `${name} için kural kaldırılsın mı?`,
  removePermissionRuleDetail: "Bu kanaldaki izinler Space'in ayarına döner.",
  removeCategoryPermissionRuleDetail: "Bu kategorideki izinler Space'in ayarına döner.",
  categoryPermissionsTitle: (name: string) => `${name} izinleri`,
  categoryPermissionsEmpty: "Kural yok. Bu kategoriyle eşitlenmiş kanallar Space'in izinlerini kullanır.",
  syncWithCategory: "Kategori ayarlarını uygula",
  syncWithCategoryTitle: (channel: string, category: string) => `#${channel}, ${category} ile eşitlensin mi?`,
  syncWithCategoryDetail: "Kanalın kendi izin kuralları kategorininkilerle değişir.",
  syncWithCategoryConfirm: "Uygula",
  syncedWithCategoryToast: "Kategoriyle eşitlendi",
  permissionsSyncedWith: (category: string) => `${category} ile eşitlenmiş`,
  permissionsFollowTip: "Bir kanal, kategorinin ayarlarını uygulayınca onu izler. Taşımak hiçbir şeyi değiştirmez.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `${name} kategorisini izliyor (silindi)` : `${name} kategorisini izliyor`),
  keepOwn: "Kendi izinlerine geç",
  keepOwnTitle: (channel: string) => `#${channel} izinleri kanala özel olsun mu?`,
  keepOwnDetail: "Üyeler için şimdilik hiçbir şey değişmez. Kategorideki sonraki değişiklikler kanala ulaşmaz.",
  keptOwnToast: "İzinler artık kanala özel",
  moveSyncTitle: (category: string) => `${category} ayarları uygulansın mı?`,
  moveSyncDetail: "Kanalı taşımak kimin ne yapabileceğini değiştirmez. Kategori ayarlarını uygula ya da kanalın izinlerini olduğu gibi koru.",
  moveKeepPermissions: "İzinleri koru",
  permissionsOwn: "Kendi izinleri",
  attachFilesNotAllowed: "Bu kanala dosya ekleyemezsin.",

  copyLink: "Bağlantıyı kopyala",
  copied: "Kopyalandı",
  copyFailed: "Panoya kopyalanamadı.",

  joinWithLink: "Kod ya da bağlantıyla katıl",
  joinWithLinkTitle: "Bir Space'e katıl",
  joinPreviewInviteOnly: "Bu Space için kişisel davet gerekir.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Space yükleniyor…",
    failed: "Önizleme yüklenemedi. Yine de katılabilirsin.",
    previewsOff: "Ayarlar'da bağlantı önizlemeleri kapalı, bu yüzden Space'in bilgileri yüklenmiyor. Yine de katılabilirsin.",
    privateMode: "Gizli mod açık, bu yüzden önizleme yüklenmiyor. Yine de katılabilirsin.",
    stillJoin: "Yine de katılabilirsin.",
    retry: "Tekrar dene",
  },
  spaceFull: "Bu Space dolu",
  joinLinkRequired: "Bir davet kodu gir ya da bir bağlantı yapıştır.",
  joinDisplayNameLabel: "Sahibine görünecek ad",
  joinDisplayNameHint: "Yalnızca katılım için onay gerekiyorsa gösterilir.",
  joinNoteLabel: "Sahibine not",
  joinNoteTooLong: "Bu not çok uzun.",
  joinHistoryLabel: "Geçmiş",
  joinHistoryLast7Days: "7 gün",
  joinHistoryLast30Days: "30 gün",
  joinHistoryLast90Days: "90 gün",
  joinHistoryAll: "Tümü",
  join: "Katıl",
  joining: "Katılınıyor…",
  close: "Kapat",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space ayarları",
  mirrorOnDevice: "Bu cihazı ayna yap",
  mirrorBadge: "Ayna",
  mirrorBadgeHelp: "Bu Space'in geçmişini ve dosyalarını hep ulaşılabilir tutar.",
  mirrorIndicator: "Bu cihaz bu Space'i başkaları için erişilebilir tutuyor",
  mirrorEnable: "Bu cihazı ayna yap",
  mirrorHelp: "Bu Space'in geçmişi ve dosyaları üyeler için burada tutulur. Yappers açık kalmalı.",
  mirrorNotSaved: "Ayna ayarı kaydedilmedi. Tekrar dene.",
  grantBotMirror: "Bu botun Space’i yansıtmasına izin ver",
  mirrorRole: "Space yansıtma",
  mirrorSpacePermissionDescription: "Bu Space'in tam kopyasını tutup üyelerle paylaşabilir.",
  mirrorNotPermitted: "Rolün bu Space'i aynalamaya izin vermiyor.",
  mirrorRevoked: "Aynalık durdu: rolün artık buna izin vermiyor.",
  mirrorLimit: "Depolama sınırı",
  mirrorLimitUnlimited: "Sınırsız",
  mirrorLimitCustom: "Özel",
  mirrorLimitCustomLabel: "Özel sınır",
  mirrorLimitCustomRange: "En az 1 GB",
  mirrorUsage: (held: string, limit: string): string => `Bu cihazda tutulan ${held} · Sınır ${limit}`,
  mirrorUsageUnlimited: (held: string): string => `Bu cihazda ${held} (Sınırsız)`,
  mirrorAtLimit: "Ayna sınırına ulaşıldı: bu Space için yeni dosya tutulmuyor.",
  mirrorOffTitle: "Ayna kapatılsın mı?",
  mirrorOffHelp: "Bu cihaz bu Space'in geçmişini ve dosyalarını tutmayı ve paylaşmayı bırakır.",
  mirrorTurnOff: "Aynayı kapat",
  mirrorFreeKept: (size: string): string => `Bu Space için tutulan dosyaları da sil (${size})`,
  mirrorFreed: (size: string): string => `Bu Space için tutulan ${size} silindi.`,
  mirrorPausedDiskFull: "Aynalık duraklatıldı: disk neredeyse dolu.",
  wakerOnDevice: "Uyuyanları uyandır",
  wakerHelp: "Bu cihaz açıkken uyuyan her üyenin kendi posta kutusundan içeriksiz bir uyandırma gönderir.",
  wakerNotSaved: "Uyandırma ayarı kaydedilmedi. Tekrar dene.",
  wakerNotPermitted: "Rolün bu Space'in üyelerini uyandırmaya izin vermiyor.",
  keysNeedUpdate: "Yappers'ı güncelleyene kadar burada çıkarmalardan sonra anahtarlar yenilenmiyor. Güncelle ya da sahibinden yenilemesini iste.",
  settingsPanelTitle: "Space ayarları",
  joinPolicyHeading: "Kimler katılabilir",
  joinPolicyLoading: "Katılım ayarı yükleniyor…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca davetle";
      case "approval":
        return "Bağlantı ve onay";
      case "open":
        return "Bağlantısı olan herkes";
    }
  },
  joinLinkCreate: "Katılma bağlantısı oluştur",
  joinSettingsOpen: "Katılım ayarları",
  joinLinkCreating: "Katılma bağlantısı oluşturuluyor…",
  joinLinkUnavailable:
    "Önce katılım ayarında bağlantılara izin ver.",
  // Kayıt olarak katılım bağlantıları (6e E1): kendi süresi, kullanım sınırı ve onayı.
  joinLinkExpiryLabel: "Geçerlilik süresi",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    if (lifetimeMs === null) return "Süresiz";
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) return `${Math.round(hours * 60)} dakika`;
    if (hours < 24) return `${hours} saat`;
    return `${hours / 24} gün`;
  },
  joinLinkUsesLabel: "En fazla kullanım",
  joinLinkUses: (uses: number | null): string =>
    uses === null ? "Sınırsız" : `${uses} kullanım`,
  joinLinkApprovalLabel: "Her katılımı onayla",
  joinLinksHeading: "Etkin bağlantılar",
  joinLinksLoading: "Bağlantılar yükleniyor…",
  joinLinkUsed: (uses: number, maxUses: number | null): string =>
    maxUses === null ? `${uses} kez kullanıldı` : `${uses}/${maxUses} kullanım`,
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "Süresiz";
    switch (remaining.unit) {
      case "expired":
        return "Süresi doldu";
      case "minutes":
        return `${remaining.count} dk kaldı`;
      case "hours":
        return `${remaining.count} sa kaldı`;
      case "days":
        return `${remaining.count} gün kaldı`;
    }
  },
  joinLinkStopped: "Artık çalışmıyor",
  joinLinkNeedsApproval: "Onay gerekli",
  joinLinkOtherDevice: "Başka cihazda oluşturuldu",
  joinLinkCopyLabel: (index: number): string => `${index}. bağlantıyı kopyala`,
  joinLinkRevoke: "İptal et",
  joinLinkRevokeLabel: (index: number): string => `${index}. bağlantıyı iptal et`,
  joinLinkRevokeTitle: "Bağlantı iptal edilsin mi?",
  joinLinkRevokeDetail: "Bundan sonra kimse bu bağlantıyla katılamaz.",
  joinLinkRevokeConfirm: "Bağlantıyı iptal et",
  joinSurge: (joins: number, until: string): string =>
    `Olası baskın: son bir saatte ${joins} katılım. Bağlantıyla gelenler ${until} saatine kadar onay bekler.`,

  // Yeni üyeler için geçmiş ilkesi (S35d, sahip kararı 55).
  historyPolicyHeading: "Mesaj geçmişi",
  historyPolicyLoading: "Geçmiş ayarı yükleniyor…",
  historyPolicyLabel: "Yeni üyeler geçmişi görsün",
  historyPolicyHint:
    "Kapalıysa yeni üyeler yalnızca sonraki mesajları görür.",

  joinRequestsLoading: "İstekler yükleniyor…",
  joinRequestsErrorTitle: "İstekler yüklenemedi",
  joinRequestsEmpty: "Bekleyen istek yok.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const base = count === 1
      ? "1 istek liste dolu olduğu için geri çevrildi."
      : `${count} istek liste dolu olduğu için geri çevrildi.`;
    return when === null ? base : `${base} Son istek ${when}.`;
  },
  joinRequestUnnamed: "Biri",
  approveRequest: "Onayla",
  denyRequest: "Reddet",
  // #35: bu cihazın gönderdiği istekler, Space listesinde; #36: onaylayanın gördüğü istekler.
  pendingJoinsTitle: "Gönderilen istekler",
  pendingJoinWaiting: "Onay bekleniyor",
  pendingJoinWaitingForMember: "Üye bekleniyor",
  pendingJoinDeclined: "İsteğin reddedildi",
  pendingJoinHoverWaiting: "Birinin seni içeri almasını bekliyorsun",
  pendingJoinHoverWaitingForMember: "Bir üyenin çevrimiçi olup seni içeri almasını bekliyorsun",
  pendingJoinHoverDeclined: "İsteğin reddedildi",
  pendingJoinUnnamed: "Bir Space",
  pendingJoinCancel: "İsteği iptal et",
  pendingJoinDismiss: "Kapat",
  pendingJoinCancelTitle: (name: string) => `${name} Space'ine katılma isteğin iptal edilsin mi?`,
  pendingJoinCancelDescription: "Aynı kod ya da bağlantıyla tekrar isteyebilirsin.",
  joinRequestSent: "İstek gönderildi",
  joinRequestSentDetail: "Onay beklerken Space listende görünür.",
  joinQueued: "Katılma sıraya alındı",
  joinQueuedDetail: "Bir üye çevrimiçi olunca yeniden sorulacak.",
  joinDeclined: (name: string) => `${name} katılma isteğini reddetti`,
  openSpace: "Aç",
  joinRequestsReview: "İncele",
  joinRequestsTitle: "Katılma istekleri",
  joinRequestsCount: (count: number) => `${count} katılma isteği`,
  approveAllRequests: (count: number) => `Tümünü onayla (${count})`,
  approveAllTitle: (count: number) => (count === 1 ? "1 istek onaylansın mı?" : `${count} istek onaylansın mı?`),
  approveAllDescription: "Her kişi Space'e hemen katılır.",
  // #52: kişi ya da rol seçici.
  searchPersonOrRolePlaceholder: "Kişi ya da rol ara",
  searchPersonPlaceholder: "Kişi ara",
  searchPersonHint: "Kişi bulmak için bir ad yaz.",
  searchingMembers: "Aranıyor…",
  searchMembersFailed: "Sonuçlar yüklenemedi. Tekrar dene.",
  searchNoMatch: "Eşleşen yok.",
  searchShowMore: "Daha fazla göster",
  removeGrantee: (name: string) => `Kaldır: ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name} simgesi`,
  setAvatar: "Simge ayarla",
  changeAvatar: "Simgeyi değiştir",
  removeAvatar: "Simgeyi kaldır",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Kategorileri yönet",
  manageCategoriesTitle: "Kategorileri yönet",
  newCategoryNameLabel: "Yeni kategori adı",
  categoryNameRequired: "Bir kategori adı gir.",
  createCategory: "Kategori oluştur",
  categoriesEmpty: "Henüz kategori yok.",
  categoryChannelCount: (count: number) => `${count} kanal`,
  archiveCategory: "Arşivle",
  moveChannelUp: "Kanalı yukarı taşı",
  moveChannelDown: "Kanalı aşağı taşı",
  moveChannelToCategory: "Kategoriye taşı",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Kanal türü",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Oluşturduğun ya da katıldığın Space'ler burada görünür.",
  pickChannelTitle: "Bir kanal seç",
  noChannelsTitle: "Henüz kanal yok",
  channelMissingTitle: "Bu kanal burada değil",
  channelMissingDescription: "Silindi ya da artık erişimin yok.",
  spaceDepartedTitle: "Artık üye değilsin",
  invitePeople: "Kişi davet et",
  markAllRead: "Tümünü okundu işaretle",
  markAllReadFailed: "Space okundu olarak işaretlenemedi.",
  spaceMenu: (name: string) => `${name} menüsü`,
  changeBackdrop: "Arka planı değiştir…",
  backdropTitle: (name: string) => `${name} arka planı`,
  backdropDescription: "Yalnızca bu cihazda.",
  backdropLegend: "Arka plan",
  backdropSave: "Arka planı kaydet",
  optional: "İsteğe bağlı",
  channelActions: (channelName: string) => `#${channelName} işlemleri`,
  moveFailed: (channelName: string) => `#${channelName} taşınamadı`,
  privateLabel: "Özel",
  readOnlyLabel: "Yalnızca okuma",
  timelineDegradedTitle: "Bu kanal yenilenemedi",
  removedMemberMayRead: "Bir yönetici çevrimiçi olana kadar, çıkarılan bir üye buradaki yeni mesajları okuyabilir.",
  channelStartLine: "Bu kanalın başlangıcı.",
  channelStartDivider: (channelName: string) => `#${channelName} kanalının başlangıcı`,
  groupStartDivider: (groupName: string) => `${groupName} grubunun başlangıcı`,
  groupStartWelcome: (groupName: string) => `${groupName} grubuna hoş geldin`,
  groupStartLine: "Bu grubun başlangıcı.",
  authorYou: "Sen",
  today: "Bugün",
  yesterday: "Dün",
  jumpToNewest: (count: number) => (count === 0 ? "En yeni mesaja git" : `${count} yeni mesaj`),
  newMessagesDivider: "Yeni mesajlar",
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  olderFailed: "Eski mesajlar yüklenemedi.",
  newerFailed: "Yeni mesajlar yüklenemedi.",
  messageActions: "Mesaj işlemleri",
  copyText: "Metni kopyala",
  deleteMessageTitle: "Bu mesaj silinsin mi?",
  deleteMessageDetail: (channelName: string) =>
    `#${channelName} kanalındaki herkes için silinir.`,
  deleteFailed: "Mesaj silinemedi",

  // Polls.
  pollCreate: "Anket oluştur",
  pollQuestion: "Soru",
  pollOption: "Seçenek",
  pollAddOption: "Seçenek ekle",
  pollRemoveOption: "Seçeneği kaldır",
  pollSingleChoice: "Tek seçim",
  pollMultipleChoice: "Birden çok seçim",
  pollShowVoters: "Kimin oy verdiğini göster",
  pollShowVotersNote: "Kapalıyken yalnızca sayılar görünür. Oylar yine imzalıdır; inceleyen üyeler kimin oy verdiğini görebilir.",
  pollCountsOnly: "Yalnızca sayılar",
  pollNoEnd: "Bitiş yok",
  pollOneHour: "1 saat",
  pollOneDay: "1 gün",
  pollThreeDays: "3 gün",
  pollOneWeek: "1 hafta",
  pollVotes: (count: number) => `${count} oy`,
  pollVoters: "Oy verenler",
  pollEnded: "Bitti",
  pollEnd: "Anketi bitir",
  pollEndTitle: "Bu anket bitirilsin mi?",
  pollEndDetail: "Bundan sonra kimse oy veremez. Sonuçlar görünür kalır.",
  pollFailed: "Anket güncellenemedi",
  pollCreateFailed: "Anket oluşturulamadı",
  pollVotersLoading: "Oy verenler yükleniyor…",
  pollVotersEmpty: "Bu seçeneği henüz kimse seçmedi.",
  pollLoadMore: "Daha fazla yükle",
  pollVotersFailed: "Oy verenler yüklenemedi.",
  pollOptionAria: (option: string, count: number, percent: number) => `${option}, ${count} oy, yüzde ${percent}`,
  pollEndsIn: (label: string) => `${label} sonra biter`,
  pollCreateAction: "Oluştur",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Tepkiler",
  addReaction: "Tepki ekle",
  reactionPickerLabel: "Bir tepki seç",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) =>
    `${emoji} ${count} tepki${mine ? ", seninki dahil" : ""}`,
  reactorsLoading: "Kimlerin tepki verdiği yükleniyor…",
  reactorsFailed: "Kimlerin tepki verdiği yüklenemedi.",
  reactors: (names: readonly string[], more: number, emoji: string) =>
    `${names.join(", ")}${more > 0 ? ` ve ${more} kişi daha` : ""} ${emoji} ile tepki verdi`,
  reactionFailed: "Tepkin güncellenemedi",
  pinMessage: "Mesajı sabitle",
  unpinMessage: "Sabitlemeyi kaldır",
  pinnedMarker: "Sabitlendi",
  pinFailed: "Mesaj sabitlenemedi",
  unpinFailed: "Sabitleme kaldırılamadı",
  pinnedMessages: "Sabitlenmiş mesajlar",
  pinnedPanelTitle: (channelName: string) => `#${channelName} kanalında sabitlenenler`,
  pinnedListLabel: (channelName: string) => `#${channelName} kanalında sabitlenmiş mesajlar`,
  pinnedClose: "Sabitlenmiş mesajları kapat",
  pinnedLoading: "Sabitlenmiş mesajlar yükleniyor…",
  pinnedErrorTitle: "Sabitlenenler yüklenemedi",
  pinnedEmpty: "Bu kanalda henüz sabitlenmiş mesaj yok.",
  pinnedMore: "Daha fazla göster",
  pinnedLoadingMore: "Sabitlenmiş mesajlar yükleniyor…",
  pinnedMoreFailed: "Diğer sabitlenmiş mesajlar yüklenemedi.",
  messageSentDescription: "Bu cihazda; henüz kimseye ulaşmadı",
  messageDeliveredDescription: "Başka birinin cihazına teslim edildi",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Hata kodu:") ? reason : `Gönderilemedi. ${reason}`,
  sent: "Gönderildi",
  messageQueued: "Gönderilmeyi bekliyor",
  messageSending: "Gönderiliyor",
  messageNotSent: "Gönderilmedi",
  discardMessage: "Mesajı at",
  editingMessage: "Mesaj düzenleniyor",
  keyEscape: "Esc",
  keyEnter: "Enter",
  editHintCancel: "iptal etmek için,",
  editHintSave: "kaydetmek için",
  editedMessageDeleted: "Bu mesaj silindi",
  composerLabel: (channelName: string) => `#${channelName} kanalına mesaj`,
  searchClear: "Temizle",
  searchResultsTitle: (channelName: string) => `#${channelName} sonuçları`,
  searchResultCount: (count: number) => `${count} sonuç`,
  searchNoneYet: "Henüz eşleşme yok. Aranacak eski mesajlar var.",
  searchNoMore: "Başka sonuç yok",
  searchMoreFailed: "Daha fazla sonuç yüklenemedi.",
  searchJumpFurther: "Bu mesaj, yüklenen geçmişten daha geride.",
  searchKeepLoading: "Yüklemeye devam et",
  searchJumpMissing: "Bu mesaj artık kanalın geçmişinde yok.",
  searchJumpFailed: "Eski mesajlar yüklenemedi. Tekrar dene.",
  blockedMessages: (count: number) => `Engellediğin birinden ${count} mesaj`,
  blockedShow: "Göster",
  blockedHide: "Gizle",
  spaceMenuUnnamed: "Space menüsü",
  channelMoved: (channelName: string) => `#${channelName} taşındı`,
  emptyChannelWelcome: (channelName: string) => `#${channelName} kanalına hoş geldin`,
  emptyChannelText: "Kanalın başı burası.",
  emptyChannelCaption: "Henüz mesaj yok. Merhaba de.",
  attachmentSavedOffline: "Cihazda",

  errorMessage: (code: string | null): string => commandErrorMessage("tr", code, "scopedSpaces.errorMessage"),
};
