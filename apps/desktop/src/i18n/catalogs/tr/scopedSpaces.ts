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

import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

export const scopedSpacesMessages: MessageCatalog["scopedSpaces"] = {
  railTitle: "Space'ler",
  railLoading: "Space'ler yükleniyor…",
  railEmptyTitle: "Henüz Space yok",
  railEmptyDescription:
    "Davet ettiğin kişilerle sohbete başlamak için bir Space oluştur.",
  railErrorTitle: "Space'ler kullanılamıyor",
  ownerBadge: "Sahip",

  dashboardTitle: "Space'lerin",
  dashboardSort: "Space'leri sırala",
  dashboardSortActivity: "Son etkinlik",
  dashboardSortName: "Ad",
  dashboardSortUnread: "Önce okunmayanlar",
  dashboardSortDock: "Dock sırası",
  dashboardNavSpaces: "Son etkinliğe göre Space'ler",
  dashboardUnreadTitle: "Okunmayanlar ve bahsetmeler",
  dashboardVoiceTitle: "Canlı ses",
  dashboardRecentTitle: "Son kanallar",
  dashboardChannelsEmpty: "Kullanılabilir metin kanalı yok.",
  dashboardNoUnread: "Tüm mesajları okudun.",
  dashboardNoVoice: "Canlı ses kanalı yok.",
  dashboardLoading: "Space etkinlikleri yükleniyor\u2026",
  dashboardRefreshFailed: "Space etkinlikleri yenilenemedi.",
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
  dashboardPeopleMore: (count: string) => `ve ${count} kişi daha`,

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
  cancel: "İptal",
  retry: "Tekrar dene",

  invalidLinkTitle: "Bu bağlantı geçerli değil.",
  invalidLinkDescription:
    "Bu bağlantıdaki Space veya kanal bu cihazda tanınamadı.",
  backToSpaces: "Space'lere dön",

  timelineLoading: "Mesajlar yükleniyor…",
  timelineErrorTitle: "Mesajlar kullanılamıyor",
  timelineLabel: (channelName: string) => `${channelName} kanalındaki mesajlar`,
  loadOlder: "Eskileri yükle",
  loadingOlder: "Daha eski mesajlar yükleniyor…",
  loadingNewer: "Daha yeni mesajlar yükleniyor…",

  editedMarker: "(düzenlendi)",
  // Space'in çift tiki (plan dilimi M07e2, sahip kararı 57): mesajın
  // okunduğu anlamına asla gelmez.
  messageSent: "Gönderildi",
  messageDelivered: "Teslim edildi",
  deletedMessage: "Mesaj silindi",
  keyPendingMessage: "Şifre çözme anahtarı bekleniyor…",
  contentPendingMessage: "Mesaj içeriği hâlâ indiriliyor…",
  malformedMessage: "Bu mesaj görüntülenemedi.",
  emptyMessageContent: "(içerik yok)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Kaydet…",
  attachmentSaving: "Kaydediliyor…",
  attachmentSaved: (destination: string) => `${destination} konumuna kaydedildi`,
  attachmentDownload: "İndir",
  attachmentDownloading: "İndiriliyor…",
  attachmentPending: "Bekleniyor…",
  attachmentUnavailable: "Kullanılamıyor",

  editMessage: "Mesajı düzenle",
  deleteMessage: "Mesajı sil",
  saveEdit: "Kaydet",
  cancelEdit: "Düzenlemeyi iptal et",
  deleting: "Siliniyor…",

  composerPlaceholder: (channelName: string) => `#${channelName} kanalına mesaj yaz`,
  send: "Gönder",
  sending: "Gönderiliyor…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Dosya ekle",

  unreadCount: (display: string) => `${display} okunmadı`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Mesajlarda ara",
  searchClose: "Aramayı kapat",
  searchQueryPlaceholder: (channelName: string) => `#${channelName} içinde ara`,
  searching: "Aranıyor…",
  searchPrompt: "Bu kanalın mesajlarında ara.",
  searchResultsEmpty: (query: string) => `“${query}” ile eşleşen mesaj yok.`,
  searchResultsErrorTitle: "Arama kullanılamıyor",
  searchResultsLabel: (channelName: string) =>
    `${channelName} kanalındaki arama sonuçları`,
  searchMore: "Diğer sonuçlar",
  searchLoadingMore: "Diğer sonuçlar yükleniyor…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Bir arama sorgusu gir.";
      case "too_long":
        return "Bu arama çok uzun: 256 baytın altında tut.";
      case "control_characters":
        return "Aramadan denetim karakterlerini kaldır.";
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
    "Bu Space'in kanallarına erişimini kaybeder. Yeni bir davetle yeniden katılabilir.",
  banMember: "Yasakla",
  banMemberTitle: (name: string) => `${name} yasaklansın mı?`,
  banMemberDetail:
    "Bu Space'in kanallarına erişimini kaybeder ve yasağı kaldırılana kadar yeniden katılamaz.",
  leaveSpace: "Space'ten ayrıl",
  leaveSpaceTitle: "Bu Space'ten ayrılmak istiyor musun?",
  leaveSpaceDetail:
    "Kanallarına erişimini kaybedersin. Yalnızca yeni bir davetle yeniden katılabilirsin.",
  leaveSpaceGone: "Artık bu Space'te değilsin.",
  memberGone: (name: string) => `${name} artık bu Space'te değil.`,
  leavingSpace: "Ayrılınıyor…",
  bannedHeading: "Yasaklılar",
  unbanMember: "Yasağı kaldır",
  unbanMemberLabel: (name: string) => `${name} için yasağı kaldır`,
  spaceDepartedNotice: (name: string) => `Artık ${name} adlı Space'in üyesi değilsin.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Son mesajlarını sil",
  deleteRecentMessagesTitle: (name: string) => `${name} kişisinin mesajları silinsin mi?`,
  deleteRecentMessagesDetail:
    "Ekleri ve tepkileriyle birlikte herkes için kaybolurlar. Bu geri alınamaz.",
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
  modifiedClientNote: "Değiştirilmiş bir uygulama kopya tutabilir.",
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
  newMemberWaitHint: "Yeni üyelerin yazmadan önce ne kadar bekleyeceği.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Kapalı" : `${minutes} dakika`),
  settingSaveFailed: (reason: string) => `Kaydedilmedi. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes} dk ${seconds} sn` : `${seconds} sn`,
  composerTooFast: (wait: string) => `Çok hızlı mesaj gönderiyorsun. ${wait} bekle.`,
  composerSlowModeWait: (wait: string) => `Yavaş mod. ${wait} sonra tekrar gönderebilirsin.`,
  composerNewMemberWait: (wait: string) => `Yeni üyeler yazmadan önce bekler: ${wait} kaldı.`,
  composerSlowModeOn: (interval: string) => `Yavaş mod: ${interval}`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Yönetici",
  memberRolesLabel: (name: string) => `${name} için roller`,
  manageRoles: "Rolleri yönet",
  manageRolesLabel: (name: string) => `${name} için rolleri yönet`,
  memberRolesEmpty: "Henüz rol yok. Space ayarlarından bir rol oluştur.",
  roleNotGrantableHint: "Sahip olmadığın bir izin içeriyor.",
  roleUpdating: "Kaydediliyor…",
  makeAdmin: "Yönetici yap",
  makeAdminTitle: (name: string) => `${name} yönetici yapılsın mı?`,
  makeAdminDetail:
    "Yöneticiler bu Space'teki her izne sahip olur. Onları yöneticilikten yalnızca sen çıkarabilirsin.",
  removeAdmin: "Yöneticilikten çıkar",
  removeAdminTitle: (name: string) => `${name} yöneticilikten çıkarılsın mı?`,
  removeAdminDetail:
    "Yalnızca rollerinin ve bu Space'in varsayılan izinlerinin verdiği izinler kalır.",
  cutUse: "Son rol değişikliğinin kullanımını kes",
  cutUseTitle: (name: string) => `${name} için son rol değişikliğinin kullanımı kesilsin mi?`,
  cutUseDetail: "O değişikliğin aldıkları artık her kanalda onun için çalışmaz.",
  cutUseConfirm: "Kullanımı kes",
  memberMessage: "Mesaj",
  memberAddFriend: "Arkadaş ekle",
  memberAddFriendSending: "İstek gönderiliyor…",
  memberBlock: "Engelle…",
  memberUnblock: "Engeli kaldır…",
  memberRemoveFriend: "Arkadaşlıktan çıkar…",
  // Ownership transfer (S38).
  transferOwnership: "Sahipliği devret",
  transferOwnershipEllipsis: "Sahipliği devret…",
  transferOwnershipTitle: (space: string, name: string) => `${space}, ${name} kişisine devredilsin mi?`,
  transferOwnershipDetail: (name: string) =>
    `Sahiplik haklarını kaybedersin. ${name} yeni sahip olur ve yönetici yetkini kaldırabilir.`,
  transferContinue: "Devam et",
  transferConfirmTitle: (space: string) => `${space} kalıcı olarak devredilsin mi?`,
  transferConfirmDetail: (name: string) => `Sahipliği sana yalnızca ${name} geri verebilir.`,
  transferTypeBefore: (_kind: "space" | "owner") => "Devretmek için",
  transferTypeAfter: (kind: "space" | "owner") => (kind === "space" ? "adını yaz." : "yaz."),
  transferDone: (name: string, space: string) => `${space} artık ${name} kişisine ait.`,
  transferRejected: "Bu Space'i yalnızca sahibi devredebilir, o da yalnızca başka bir üyeye.",
  transferNotMember: (name: string) => `${name} artık bu Space'in üyesi değil.`,
  transferStale: "Bu Space'in sahipliği bu arada değişti.",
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
  roleNameInvalid: "En fazla 100 bayt kullan ve denetim karakteri ekleme.",
  roleMemberCount: (count: number) => `${count} üye`,
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "İzin yok";
    const named = labels.join(", ");
    return more > 0 ? `${named} ve ${more} izin daha` : named;
  },
  permissionNotHeldHint: "Bu izne sahip değilsin, bu yüzden veremezsin.",
  roleAllPermissions: "Tüm izinler",
  roleAllPermissionsDetail: "Tüm izinleri seçer. Admin atamasını yalnız Space sahibi yapabilir.",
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
        return "Sesli kanallara katıl";
      case "speak":
        return "Konuş";
      case "stream":
        return "Yayın aç";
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
      case "manage_channels":
        return "Kanalları yönet";
      case "manage_roles":
        return "Rolleri yönet";
      case "manage_space":
        return "Space'i yönet";
      case "moderate_messages":
        return "Mesajları denetle";
      case "pin_messages":
        return "Mesajları sabitle";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Özel kanal",
  channelGranteesLegend: "Kimler okuyup yazabilir",
  channelGranteesLoading: "Üyeler ve roller yükleniyor…",
  channelGranteesEmpty: "Henüz seçilebilecek bir rol ya da başka bir üye yok.",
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
    "Özel: bu kanalı yalnızca bu izinler, sahip ve yöneticiler okuyabilir.",
  channelAccessOpenNote: "Bu kanalı her üye okuyabilir.",
  revokeAccess: "Kaldır",
  revokeAccessLabel: (name: string) => `${name} için erişimi kaldır`,
  revokeAccessTitle: (name: string) => `${name} için erişim kaldırılsın mı?`,
  revokeAccessDetail:
    "Başka bir izin, bir rol ya da sahip veya yönetici olmak hâlâ izin vermiyorsa bu kanalı artık okuyamaz.",
  addAccessHeading: "Erişim ekle",
  addAccessGranteeLabel: "Üye veya rol",
  addAccessGranteePlaceholder: "Kimi ekleyeceğini seç…",
  addAccessGranteeRequired: "Bir üye veya rol seç.",
  addAccessModeLabel: "İzin",
  addAccess: "Ekle",
  addAccessNoneLeft: "Eklenebilecek herkesin zaten erişimi var.",
  addAccessRule: "Kural ekle",
  editAccessLabel: (name: string) => `${name} i\u00e7in eri\u015fimi d\u00fczenle`,
  editAccessTitle: (name: string) => `${name} i\u00e7in eri\u015fim`,
  saveAccess: "Kaydet",
  editAccessRegrantFailed: (message: string) =>
    `Eski kural kald\u0131r\u0131ld\u0131 ama yenisi eklenemedi. ${message} Eklemek i\u00e7in yeniden kaydet.`,
  addAccessHistoryLabel: "Önceki mesajları görebilir",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "İzinler",
  channelPermissionsLoading: "İzinler yükleniyor…",
  channelPermissionsEmpty: "Kural yok. Üyeler burada Space'in izinlerini kullanır.",
  addPermissionRuleHeading: "İzin kuralı ekle",
  permissionRuleTargetLabel: "Rol veya herkes",
  permissionRuleTargetRequired: "Bir rol ya da herkesi seç.",
  editPermissionRuleLabel: (name: string) => `${name} için izinleri düzenle`,
  editPermissionRuleTitle: (name: string) => `${name} için izinler`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Varsayılan";
      case "allow":
        return "İzin ver";
      case "deny":
        return "Engelle";
    }
  },
  permissionRuleAllowed: (labels: string) => `İzin: ${labels}`,
  permissionRuleDenied: (labels: string) => `Engel: ${labels}`,
  removePermissionRule: "Kaldır",
  removePermissionRuleLabel: (name: string) => `${name} için kuralı kaldır`,
  removePermissionRuleTitle: (name: string) => `${name} için kural kaldırılsın mı?`,
  removePermissionRuleDetail: "Bu kanaldaki izinler Space'in verdiği hale döner.",
  attachFilesNotAllowed: "Bu kanala dosya ekleyemezsin.",

  copyLink: "Bağlantıyı kopyala",
  copied: "Kopyalandı",
  copyFailed: "Panoya kopyalanamadı.",

  joinWithLink: "Kodla katıl",
  joinWithLinkTitle: "Bir Space'e katıl",
  joinPreviewInviteOnly: "Bu Space için kişisel davet gerekir.",
  spaceFull: "Bu Space dolu",
  joinLinkRequired: "Bir davet kodu gir ya da bir bağlantı yapıştır.",
  joinDisplayNameLabel: "Sahibine görünecek ad",
  joinDisplayNameHint: "Yalnızca katılım sahibin onayını gerektirirse gösterilir.",
  joinNoteLabel: "Sahibine not",
  joinNoteTooLong: "Bu not çok uzun.",
  joinHistoryLabel: "Geçmiş",
  joinHistoryLast7Days: "Son 7 gün",
  joinHistoryLast30Days: "Son 30 gün",
  joinHistoryAll: "Tümü",
  join: "Katıl",
  joining: "Katılınıyor…",
  joinRequestPending: "İsteğin gönderildi. Onaylandığında katılmak için Onayı kontrol et'e bas.",
  joinCheckApproval: "Onayı kontrol et",
  joinStillWaiting: "Hâlâ onay bekleniyor.",
  close: "Kapat",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space ayarları",
  mirrorOnDevice: "Bu cihazda aynala",
  mirrorBadge: "Ayna",
  mirrorBadgeHelp: "Bu Space'in geçmişini ve dosyalarını erişilebilir tutar.",
  mirrorEnable: "Aynayı aç",
  mirrorHelp: "Bu Space'in tüm geçmişini ve dosyalarını bu cihazda tutar ve üyelerle paylaşır. Yappers açık kalmalı; pencereyi kapatınca tepside çalışmaya devam eder.",
  mirrorNotSaved: "Ayna ayarı kaydedilmedi. Yeniden başlatınca sıfırlanabilir. Lütfen tekrar deneyin.",
  settingsPanelTitle: "Space ayarları",
  updateToManage: "Bu Space'i yönetmek için güncelle",
  joinPolicyHeading: "Kimler katılabilir",
  joinPolicyLoading: "Katılım ilkesi yükleniyor…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca davetle";
      case "approval":
        return "Bağlantısı olan herkes, onayla";
      case "open":
        return "Bağlantısı olan herkes";
    }
  },
  joinLinkCreate: "Bağlantı oluştur",
  joinLinkCreating: "Katılım bağlantısı oluşturuluyor…",
  joinLinkUnavailable:
    "Bağlantı oluşturmadan önce ilkeyi bağlantılara izin verecek şekilde ayarla.",
  // Kayıt olarak katılım bağlantıları (6e E1): kendi süresi, kullanım sınırı ve onayı.
  joinLinkExpiryLabel: "Süre",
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
  joinLinkNeedsApproval: "Onaylı",
  joinLinkOtherDevice: "Başka bir cihazda oluşturuldu",
  joinLinkCopyLabel: (index: number): string => `${index}. bağlantıyı kopyala`,
  joinLinkRevoke: "İptal et",
  joinLinkRevokeLabel: (index: number): string => `${index}. bağlantıyı iptal et`,
  joinLinkRevokeTitle: "Bu bağlantı iptal edilsin mi?",
  joinLinkRevokeDetail: "Bundan sonra kimse bu bağlantıyla katılamaz.",
  joinLinkRevokeConfirm: "Bağlantıyı iptal et",
  joinSurge: (joins: number, until: string): string =>
    `Olası baskın: son bir saatte ${joins} katılım. Bağlantıyla katılımlar ${until} saatine kadar onay bekliyor.`,

  // Yeni üyeler için geçmiş ilkesi (S35d, sahip kararı 55).
  historyPolicyHeading: "Mesaj geçmişi",
  historyPolicyLoading: "Geçmiş ayarı yükleniyor…",
  historyPolicyLabel: "Yeni üyeler önceki mesajları görsün",
  historyPolicyHint:
    "Kapalıyken yeni üyeler yalnızca katıldıktan veya eklendikten sonra gönderilen mesajları görür.",

  joinRequestsLoading: "İstekler yükleniyor…",
  joinRequestsErrorTitle: "İstekler kullanılamıyor",
  joinRequestsEmpty: "Bekleyen istek yok.",
  joinRequestUnnamed: "Biri",
  approveRequest: "Onayla",
  denyRequest: "Reddet",

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name} simgesi`,
  setAvatar: "Simge ayarla",
  removeAvatar: "Simgeyi kaldır",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Kategorileri yönet",
  manageCategoriesTitle: "Kategorileri yönet",
  newCategoryNameLabel: "Yeni kategori adı",
  categoryNameRequired: "Bir kategori adı gir.",
  createCategory: "Kategori oluştur",
  categoriesEmpty: "Henüz kategori yok.",
  categoryChannelCount: (count: number) => `${count} kanal`,
  renameCategoryLabel: (name: string) => `${name} adını değiştir`,
  archiveCategory: "Arşivle",
  moveChannelUp: "Kanalı yukarı taşı",
  moveChannelDown: "Kanalı aşağı taşı",
  moveChannelToCategory: "Kategoriye taşı",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Kanal türü",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Oluşturduğun ya da katıldığın Space'ler değiştiricide görünür.",
  pickChannelTitle: "Bir kanal seç",
  noChannelsTitle: "Henüz kanal yok",
  channelMissingTitle: "Bu kanal burada değil",
  channelMissingDescription: "Silindi ya da artık erişimin yok.",
  spaceDepartedTitle: "Artık üye değilsin",
  invitePeople: "Kişi davet et",
  spaceMenu: (name: string) => `${name} menüsü`,
  changeBackdrop: "Arka planı değiştir…",
  backdropTitle: (name: string) => `${name} arka planı`,
  backdropDescription: "Yalnızca bu cihazda. Diğer üyeler kendi görünümlerini korur.",
  backdropLegend: "Arka plan",
  backdropSave: "Arka planı kaydet",
  optional: "İsteğe bağlı",
  channelActions: (channelName: string) => `#${channelName} işlemleri`,
  moveFailed: (channelName: string) => `#${channelName} taşınamadı`,
  privateLabel: "Özel",
  readOnlyLabel: "Salt okunur",
  timelineDegradedTitle: "Bu kanal yenilenemedi",
  channelStartLine: "Bu kanalın başlangıcı.",
  channelE2eeNote: "Uçtan uca şifreli; geçmiş üyelerin cihazlarında durur.",
  authorYou: "Sen",
  today: "Bugün",
  yesterday: "Dün",
  jumpToNewest: (count: number) => (count === 0 ? "En yeni mesaja git" : `${count} yeni mesaj`),
  newMessagesDivider: "Yeni mesajlar",
  newMessagesAnnouncement: (count: number) => `${count} yeni mesaj`,
  olderFailed: "Eski mesajlar yüklenemedi.",
  newerFailed: "Yeni mesajlar yüklenemedi.",
  messageActions: "Mesaj işlemleri",
  copyText: "Metni kopyala",
  deleteMessageTitle: "Bu mesaj silinsin mi?",
  deleteMessageDetail: (channelName: string) =>
    `#${channelName} kanalındaki herkes için, cihazlarına silme ulaştıkça kaldırılacak.`,
  deleteFailed: "Mesaj silinemedi",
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
  pinnedPanelTitle: (channelName: string) => `#${channelName} sabitlenenleri`,
  pinnedListLabel: (channelName: string) => `#${channelName} kanalında sabitlenmiş mesajlar`,
  pinnedClose: "Sabitlenmiş mesajları kapat",
  pinnedLoading: "Sabitlenmiş mesajlar yükleniyor…",
  pinnedErrorTitle: "Sabitlenmiş mesajlar yüklenemedi",
  pinnedEmpty: "Bu kanalda henüz sabitlenmiş mesaj yok.",
  messageSentDescription: "Bu cihazda; henüz başka bir kişinin cihazında yok",
  messageDeliveredDescription: "Başka bir kişinin cihazına teslim edildi",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => `Gönderilemedi. ${reason}`,
  sent: "Gönderildi",
  messageQueued: "Gönderilmeyi bekliyor",
  messageSending: "Gönderiliyor",
  messageNotSent: "Gönderilmedi",
  discardMessage: "Vazgeç",
  editingMessage: "Mesaj düzenleniyor",
  keyEscape: "Esc",
  keyEnter: "Enter",
  editHintCancel: "iptal,",
  editHintSave: "kaydet",
  editedMessageDeleted: "Bu mesaj silindi",
  composerLabel: (channelName: string) => `#${channelName} kanalına mesaj`,
  enterToSend: "Göndermek için Enter",
  searchClear: "Aramayı temizle",
  searchResultsTitle: (channelName: string) => `#${channelName} sonuçları`,
  searchResultCount: (count: number) => `${count} sonuç`,
  searchNoMore: "Başka sonuç yok",
  searchMoreFailed: "Daha fazla sonuç yüklenemedi.",
  searchJumpFurther: "Bu mesaj, yüklenen geçmişten daha geride.",
  searchKeepLoading: "Yüklemeye devam et",
  searchJumpMissing: "Bu mesaj artık kanalın geçmişinde yok.",
  searchJumpFailed: "Eski mesajlar yüklenemedi. Yeniden dene.",
  blockedMessages: (count: number) => `Engellediğin birinden ${count} mesaj`,
  blockedShow: "Göster",
  blockedHide: "Gizle",
  spaceMenuUnnamed: "Space menüsü",
  channelMoved: (channelName: string) => `#${channelName} taşındı`,
  emptyChannelWelcome: (channelName: string) => `#${channelName} kanalına hoş geldin`,
  emptyChannelText: "Kanalın başlangıcı burası. Buradaki her şey doğrudan üyelerin cihazları arasında eşitlenir.",
  emptyChannelCaption: "Henüz mesaj yok. Merhaba de.",
  attachmentSavedOffline: "Çevrimdışı kayıtlı",

  // Encryption statements, where the concepts draw them (owner decision D2, flipped 2026-09-26).
  e2eeStatement: "Uçtan uca şifreli",
  e2eeAbbreviation: "E2EE",
  e2eeShort: "Şifreli",
  channelE2eeTooltip: "Bu kanaldaki mesajlar uçtan uca şifreli",
  composerE2eeTooltip: "Mesajlar uçtan uca şifreli ve önce senin cihazlarında saklanır",
  composerE2eeBandDetail: "eşten eşe iletilir",

  errorMessage: (code: string | null): string => {
    const platformVaultError = code === null ? null : platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    const shortCodeError = code === null ? null : shortCodeErrorMessage(code);
    if (shortCodeError !== null) return shortCodeError;
    switch (code) {
      case "scoped_invalid_input":
        return "Bu girdi geçerli değil.";
      case "scoped_not_member":
        return "Bu Space'in üyesi değilsin.";
      case "scoped_no_channel_access":
        return "Bu kanala erişimin yok.";
      case "scoped_not_found":
        return "O Space veya kanal bulunamadı.";
      case "scoped_rejected":
        return "Space bu işlemi reddetti.";
      case "scoped_space_full":
        return "Bu Space dolu";
      case "scoped_space_limit_reached":
        return "Space sınırına ulaştın (200). Başka birine katılmak için bir Space'ten ayrıl.";
      case "scoped_action_changed":
        return "Bu işlem hazırlanırken durum değişti. Tekrar dene.";
      case "scoped_network_unavailable":
        return "Ağ şu anda kullanılamıyor.";
      case "attachment_fetch_intent_changed":
        return "Bu dosyanın bilgileri değişti. İndirmeyi yeniden dene.";
      case "attachment_automatic_download_limit":
        return "Bu dosya otomatik indirmek için çok büyük; indirmek için İndir'e bas.";
      case "scoped_attachment_content_unavailable":
        return "Bu cihazda dosyalar şu an indirilemiyor.";
      case "scoped_attachment_no_connected_peer":
        return "Dosya şu an bağlı Space üyelerinden indirilemiyor.";
      case "scoped_attachment_peers_refused":
        return "Space üyeleri bu dosyayı şu an sağlayamıyor.";
      case "scoped_attachment_transfers_failed":
        return "Dosya indirmesi kesildi.";
      case "peer_needs_update":
        return "Karşı taraf bunun için Yappers'ı güncellemeli.";
      case "scoped_storage_unavailable":
      case "pending_send_storage_failed":
        return "Yerel depolama şu anda bu cihazda kullanılamıyor.";
      case "pending_sends_full":
        return "Gönderilmeyi bekleyen çok fazla mesaj var. Önce bazılarını gönder ya da sil.";
      case "scoped_audio_unavailable":
        return "Bu cihazın mikrofonları ve hoparlörleri şu anda listelenemiyor. Birinin bağlı olduğunu kontrol et, sonra yeniden dene.";
      case "scoped_word_filter_blocked":
        return "Bu Space'in kelime filtresi o mesajı engelliyor. Kelimeleri değiştirip tekrar gönder.";
      case "scoped_change_too_large":
        return "Bu değişiklik şimdilik çok fazla üyeyi etkiliyor. Bir güncellemeden sonra yapılabilecek.";
      case "nothing_to_cut":
        return "Kesilecek bir şey yok.";
      case "scoped_update_required":
        return "Bu Space'i yönetmek için Yappers'ı güncelle.";
      case "scoped_send_paced":
        return "Çok hızlı mesaj gönderiyorsun. Biraz bekle.";
      case "scoped_newcomer_probation":
        return "Yeni üyeler ilk günlerinde bağlantı, dosya veya 3'ten fazla bahsetme gönderemez.";
      case "scoped_voice_call_full":
        return "Bu görüşme dolu (75 kişi).";
      case "scoped_voice_call_full_capacity":
        return "Bu görüşme dolu: üyelerin bağlantıları daha fazla kişiyi taşıyamıyor.";
      case "scoped_voice_call_needs_update":
        return "Daha fazla kişinin katılabilmesi için bu görüşmedeki birinin Yappers'ı güncellemesi gerekiyor.";
      case "scoped_internal":
        return "Bu cihazda bir şeyler ters gitti.";
      case "call_not_ended":
        return "Mevcut görüşme sona ermedi. Yeniden dene.";
      case "scoped_avatar_invalid_type":
        return "Bir PNG veya JPEG görseli seç.";
      case "scoped_avatar_empty":
        return "O görsel dosyası boş.";
      case "scoped_avatar_too_large":
        return "O görsel çok büyük (en fazla 512 KiB).";
      // Legacy picker/selection codes reused by the scoped composer's own
      // attach/remove/discard actions (see this file's own top-of-module
      // doc for exactly which calls can return each one).
      case "space_attachment_selection_invalid":
        return "Seçilen ek kümesi boş veya artık geçerli değil.";
      case "space_attachment_selection_expired":
        return "Seçilen eklerin süresi doldu. Onları tekrar seç.";
      case "space_attachment_selection_in_use":
        return "Bu ek seçimi zaten gönderiliyor.";
      case "space_attachment_selection_capacity":
        return "Çok fazla ek seçimi sürüyor. Birazdan tekrar dene.";
      case "space_attachment_picker_unavailable":
        return "Dosya seçici şu anda kullanılamıyor.";
      case "space_attachment_source_unavailable":
        return "Bunlardan biri okunabilir bir dosya değil: taşınmış olabilir ya da bir klasördür.";
      case "space_attachment_selection_full":
        return "Bir mesaja en fazla 8 dosya eklenebilir.";
      case "space_attachment_paste_too_large":
        return "Bu yapıştırmak için çok büyük. Ataç düğmesiyle ekle ya da sürükleyip bırak.";
      case "space_attachment_paste_invalid":
        return "Yapıştırılacak bir şey yoktu.";
      case "space_attachment_staging_unavailable":
        return "Bu cihaz yapıştırılan dosyanın bir kopyasını saklayamadı. Boş yeri kontrol et, sonra yeniden dene.";
      case "space_authority_unavailable":
        return "Hesabın henüz hazır değil. Birazdan tekrar dene.";
      case "state_unavailable":
        return "Bu cihazın yerel durumu geçici olarak kullanılamıyor.";
      case "backend_unavailable":
        return "Arka uç geçici olarak kullanılamıyor.";
      case "device_unlock_failed":
        return "Cihazının kilidi açılamadı. Tekrar dene.";
      case "already_in_call":
        return "Zaten bir görüşmedesin. Önce onu bitir.";
      default:
        return "Bir şeyler ters gitti.";
    }
  },
};
