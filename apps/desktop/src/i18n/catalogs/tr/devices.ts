import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";



export const deviceMessages: MessageCatalog["devices"] = {
  thisDeviceRevokedShort: "Cihaz kaldırıldı",
  thisDeviceRevoked: "Bu cihaz kaldırıldı",
  thisDeviceRevokedDetail: "Artık bağlanamaz. Geri girmek için kurtarma kelimelerini ya da başka bir cihazını kullan.",
  setUpAgain: "Bu cihazı yeniden kur",
  setUpAgainTitle: "Bu cihaz yeniden kurulsun mu?",
  setUpAgainDetail:
    "Bu cihaz eşleştirmeden ya da kelimelerinle geri yüklemeden başlar. Eski veriler bu bilgisayarda bir kenarda tutulur, silinmez.",
  setUpAgainConfirm: "Yeniden kur",
  title: "Cihazlar",
  backToSettings: "Ayarlara dön",
  fieldTitle: "Cihaz haritası",
  archiveTitle: "Kaldırılan cihazlar",
  connectedTitle: "Bağlantılar",

  connectedRefresh: "Yenile",
  connectedLoading: "Bağlantılar yükleniyor…",
  connectedUpdating: "Bağlantılar yenileniyor…",
  connectedUnavailable: "Bağlantı bilgisi henüz yok.",
  connectedUnavailableHint: "Ağ hazır olunca tekrar dene.",
  orbitFailed: "Cihaz haritası gösterilemedi.",
  connectedReadFailed: "Bağlantılar yenilenemedi",
  connectedRetryHint: "Güncel bağlantıları görmek için tekrar dene.",
  connectedEmpty: "Bu cihaz şu an kimseye bağlı değil.",
  connectedPartial: "Bazı bağlantılar eksik olabilir.",
  connectedCaptured: "Son okuma",
  connectedCount: (count: number, partial: boolean) => `${partial ? "En az " : ""}${count} bağlı kişi`,
  connectedServersTitle: "Sunucular",
  connectedOtherTitle: "Diğer bağlantılar",
  connectedServerMailbox: "Posta kutusu",
  connectedServerPush: "Bildirim servisi",
  connectedServerMirror: (space: string) => `Space aynası: ${space}`,
  connectedServerMirrorGeneric: "Space aynası",
  connectedFriend: "Arkadaş",
  connectedMember: "Space üyesi",
  connectedBot: "Bot",
  connectedPairing: "Eşleştirme",
  connectedFriendRequest: "Arkadaşlık isteği",
  connectedJoinRequest: "Katılma isteği",
  connectedUnknown: "Bilinmeyen bağlantı",
  connectedDirectLan: "Doğrudan · aynı ağ",
  connectedDirectInternet: "Doğrudan · internet",
  connectedRelayHost: (host: string) => `Sunucu · ${host}`,
  connectedSince: "Bağlantı başlangıcı",
  logDmReceived: "DM alındı",
  logDmSent: "DM gönderildi",
  logReadReceipt: "Okundu bildirimi",
  logSpaceMessage: (space: string | null) => space === null ? "Space mesajı" : `Space mesajı · ${space}`,
  logMailboxFetch: "Posta kutusu kontrol edildi",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Doğrudan" : path === "relayed" ? "Sunucu üzerinden" : "Yol bilinmiyor",
  ledgerTitle: "Cihazların",
  ledgerDescription: "Önce bu cihaz, sonra diğer cihazların.",
  hideRemoved: "Kaldırılan cihazları gizle",
  securityNotesTitle: "Güvenlik notları",
  rootSeedNote:
    "Hesabını kurtarma kelimelerin yönetir. Eşleştirdiğin cihazlara gönderilmez.",
  pairingNote:
    "Eşleştirme hesabına bir cihaz ekler. Eşitlenmesi biraz sürebilir.",
  revocationNote:
    "Kaldırılan cihazın oturumu kapanır. Cihazda zaten olan bilgiler silinmez.",
  emptyTitle: "Bu cihaz listede yok",
  emptyDescription:
    "Henüz cihaz listende yok. Birazdan tekrar dene.",
  unavailableTitle: "Cihazlar henüz hazır değil",
  unavailableDescription:
    "Cihaz listesi henüz yüklenmedi. Tekrar dene.",
  onlyThisDeviceTitle: "Şimdilik yalnızca bu cihaz",
  onlyThisDeviceDescription:
    "Başka bir cihaz eşleştirip Yappers'ı orada da kullan.",
  activeCount: (count: number) => `${count} oturum açık`,
  pendingCount: (count: number) => `${count} eşleşmedi`,
  inactiveCount: (count: number) => `${count} etkin değil`,
  conflictCount: (count: number) => `${count} sorunlu`,
  revokedCount: (count: number) => `${count} kaldırıldı`,
  openDetails: (name: string) => `${name} ayrıntılarını aç`,
  inspectorTitle: "Cihaz ayrıntıları",
  closeDetails: "Cihaz ayrıntılarını kapat",
  connectionOnline: "Çevrimiçi",
  connectionChecking: "Bağlantı kontrol ediliyor",
  connectionOffline: "Çevrimdışı",
  connectionUnknown: "Bağlantı bilinmiyor",
  statusLabel: "Durum",
  nameLabel: "Ad",
  platformLabel: "Platform",
  addedLabel: "Eklendi",
  lastSeenLabel: "Son görülme",
  rename: "Yeniden adlandır",
  renameTitle: "Bu cihazı yeniden adlandır",
  renameDescription: "Diğer cihazlarının bu cihaz için gördüğü ad.",
  renameLabel: "Cihaz adı",
  renameReset: "Bilgisayarın adını kullan",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "Cihaz kimliği",
  keyVersion: "Anahtar sürümü",
  endpoint: "Ağ kimliği",
  endpointNotProjected: "Mevcut değil",
  copyDeviceId: "Cihaz kimliğini kopyala",
  copyEndpointId: "Ağ kimliğini kopyala",
  copyManifestId: "Cihaz listesi kimliğini kopyala",
  deviceIdCopied: "Cihaz kimliği kopyalandı.",
  deviceIdCopyFailed: "Cihaz kimliği kopyalanamadı.",
  endpointIdCopied: "Ağ kimliği kopyalandı.",
  endpointIdCopyFailed: "Ağ kimliği kopyalanamadı.",
  manifestCopied: "Cihaz listesi kimliği kopyalandı.",
  manifestCopyFailed: "Cihaz listesi kimliği kopyalanamadı.",
  technicalDetails: "Teknik ayrıntılar",
  manifestId: "Cihaz listesi kimliği",
  revokeExplanation:
    "Oturumu kapanır. Yeni mesajları okuyamaz, senin adına bir şey yapamaz.",
  revokeLocalNote: "Bu cihazı kullandığın için buradan kaldırılamaz.",
  revokedNote: "Bu cihazın oturumu kapatıldı.",
  revokeNeedsAdminNote:
    "Cihaz kaldırmak için bu cihazda hesap yönetimini kurtarma kelimelerinle aç.",
  revokeUnavailableNote: "Bu cihaz şu an kaldırılamaz.",
  removedTitle: "Cihaz bulunamadı",
  removedDescription: "Bu cihaz artık hesabının cihaz listesinde yok.",
  detailHelp:
    "Cihazlarından biri. Kaldırırsan oturumu kapanır.",
  comparisonTitle: "Kelimeleri karşılaştır",
  comparisonApproverStep: "Yeni cihaz dört kelime gösteriyor. Aynıysa devam et.",
  comparisonApproverAccount: "Eklenecek hesap",
  comparisonNoName: "Ad belirlenmemiş",
  comparisonMatch: "Aynı",
  comparisonMismatch: "Farklı",
  comparisonApproverConfirmed: "Yeni cihaz bekleniyor…",
  comparisonWhy: "Kelimeler neden var?",
  comparisonWhyBody:
    "Kelimeler aynıysa iki cihaz birbiriyle konuşuyordur; kodunu kopyalayan biri araya giremez. Diğer cihazda kelime yoksa \"Farklı\"yı seç.",
  pairingAuthorityExplanation:
    "Yeni cihaz hesabına tam erişim kazanır.",
  pairingEnterCode: "Bunun yerine kod gir",
  showCodeStep: "Yeni cihazında \"Başka bir cihazla eşleştir\"i seç. Telefon bu QR'ı tarar; bilgisayar kısa kodu yazar.",
  shortCodeLabel: "Kısa kod",
  longCodeToggle: "Uzun kodu göster",
  enterCodeInstead: "Bunun yerine kod gir",
  showCodeInstead: "Bunun yerine kod göster",
  codeExpired: "Bu kodun süresi doldu.",
  newCode: "Yeni kod",
  keepCodePrivateBody:
    "Yalnızca kendi cihazınla tara. Ekran paylaşımında ya da fotoğrafta gösterme.",
  reachingNewDevice: "Bağlanıyor…",
  comparisonApproverStepReverse:
    "Yeni cihazının gösterdiği dört kelimeye dokun, sonra \"Aynı\"ya bas.",
  comparisonWhyBodyReverse:
    "Yeni cihazında kelime yok mu? Bu kodu başkası kullanmış. \"Farklı\"yı seç.",
  pairingApproved: "Cihaz onaylandı",
  pairingApprovedDetail: "Cihaz eklendi. Eşitlenmesi biraz sürebilir.",
  adminSeedExplanation:
    "Bu cihaz hesabının cihazlarını yönetebilir. Kelimeler gönderince silinir.",
  revokeDevice: "Cihazı kaldır",
  revokeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  revokeConfirmDescription:
    "Yeni mesajları okuyamaz, senin adına bir şey yapamaz. Üzerindekiler kalır.",
  cleanupLabel: "Ayrıca son mesajlarını her yerden sil",
  cleanupOff: "Kapalı",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 saat" : windowMs === 86_400_000 ? "24 saat" : "7 gün",
  cleanupCounting: "Sayılıyor...",
  cleanupCount: (count: number) =>
    count === 0 ? "Silinecek bir şey yok" : `${count} mesaj silinecek`,
  cleanupDone: (count: number) => `${count} mesaj silindi`,
  revoked: "Cihaz kaldırıldı",
  neverConnectedNote: "Bu cihaz eşleşmeyi hiç tamamlamadı.",
  removeDevice: "Kaldır",
  removeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  removeConfirmDescription: "Eşleşmeyi hiç tamamlamadı. Hesabından kaldırılır.",
  removeDone: "Cihaz kaldırıldı",
  revokeCommittedDegraded:
    "Cihaz kaldırıldı; bazı ekranların güncellenmesi biraz sürebilir.",
  pairDevice: "Cihaz eşleştir",
  localDevice: "Bu cihaz",
  otherDevice: (index: number | null) =>
    index === null ? "Diğer cihaz" : `Diğer cihaz ${index}`,
  enableAdmin: "Hesap yönetimini aç",
  enableAdminSubtitle: "Bu hesabın kurtarma kelimelerini gir",
  seedWords: "Kurtarma kelimeleri",
  seedWordN: (index: number) => `${index}. kurtarma kelimesi`,
  showSeedWords: "Kelimeleri göster",
  pairNewDevice: "Cihaz eşleştir",

  pairingCode: "Eşleştirme kodu",
  pairingCodeHint: "Yeni cihazın kısa kodu (XXXXX-XXXXX) ya da uzun kodu.",
  pairingConnecting: "Bağlanıyor…",
  pairingCodeInvalid: "Bu bir eşleştirme kodu değil. Yeni cihazdaki kodun tamamını kopyala.",
  pair: "Eşleştir",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Oturum açık";
      case "revoked":
        return "Kaldırıldı";
      case "conflict":
        return "Sorunlu";
      case "pending":
        return "Eşleşmedi";
      case "inactive":
        return "Etkin değil";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Kaldırılıyor…";
      case "publishing":
        return "Kaldırma tamamlanıyor…";
      case "failed":
        return "Kaldırma tamamlanamadı";
    }
  },
  retryRemoval: (count: number) => count === 1 ? "Kaldırmayı yeniden dene" : `${count} kaldırmayı yeniden dene`,
  removalTitle: "Cihaz kaldırmaları",
  // #32/#34: geri yükleme adımı (yedek araması, sonra kullanmadığın cihazlar) ve kullanılmayan cihaz şeridi.
  restore: {
    fetchUnlock: "Yedeğinin bir kopyasını istemek için kilidi aç.",
    unlockToFetch: "Kilidi aç ve iste",
    askPending: "Önceki isteğin hâlâ tamamlanıyor. Biraz sonra tekrar dene.",
    title: "Hesabın geri yükleniyor",
    connectingDevice: (name: string) => `${name} adlı cihazına bağlanılıyor…`,
    searching: "Yedeğin aranıyor",
    searchingDetail:
      "Güvendiğin arkadaşlar şifreli bir kopya saklar. Birkaç dakika sürebilir.",
    found: "Yedek bulundu. Geri yükleniyor…",
    needsUnlock: "Yedeğin bulundu. Geri yüklemek için kilidi aç.",
    restore: "Geri yükle",
    installed: "Arkadaşlar ve Space'ler döndü",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) =>
      `${contacts} arkadaş geri yüklendi, ${waiting} arkadaş bekleniyor, ${failed} doğrulanamadı; ${spaces} Space geri yüklendi.`,
    continueWithoutBackup: "Yedeksiz devam et",
    skipTitle: "Yedeğin olmadan başlansın mı?",
    skipDescription: "Arkadaşların eski yedeğini şimdilik saklar. Yeniden yedek aldığında senin yedeğin onlarınkinin yerine geçer.",
    continue: "Devam et",
    reviewTitle: "Eski cihazları kaldır",
    reviewLead: "Sen kaldırana kadar bu cihazlar yeni mesajlarını okuyabilir.",
    lastSeen: (ago: string) => `Son görülme ${ago}`,
    notSeen: "Geri yüklemeden beri görülmedi",
    removeSelected: (count: number) => `Seçilenleri kaldır (${count})`,
    keepAll: "Hepsini tut",
    reviewDone: "Tamam",
    removeTitle: (count: number) => `${count} cihaz kaldırılsın mı?`,
    removeDescription: "Artık mesajlarını almazlar. Elinde olan bir cihazı yeniden eşleştirebilirsin.",
    removed: (count: number) => `${count} cihaz kaldırıldı`,
    removeIncomplete: "Bazı cihazlar kaldırılamadı. Cihazlar'dan tekrar dene.",
    removeSkipped: (count: number) => `${count} seçili cihaz artık uygun olmadığı için kaldırılmadı.`,
    confirmTitle: "Yedeğin bulundu",
    settingsOverwrite: "Geri yüklemeyi tamamlamak, bu cihazdaki ayarları yedekteki ayarlarla değiştirebilir.",
    targetChanged: "Bu yedek artık geri yüklenemiyor.",
    searchFailed: "Yedek araması tamamlanamadı.",
    confirmBody: (holder: string | null) =>
      holder === null
        ? "Güvendiğin bir arkadaşın yedeğinin bir kopyasını saklıyor. Geri yüklensin mi?"
        : `${holder}, yedeğinin bir kopyasını saklıyor. Geri yüklensin mi?`,
    confirmMade: "Oluşturulma",
    confirmFound: "Bulunma",
    confirmHolds: "İçindekiler",
    holds: (contacts: number, spaces: number) => `${contacts} arkadaş, ${spaces} Space`,
    notNow: "Şimdi değil",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `Bu hesabın daha yeni bir yedeği var (sürüm ${newer}). Bu kopya daha eski: yüklersen önceki bir durum geri gelir.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "Bu kişiler arkadaşın olarak yanıt verdi",
      lead: "Yeniden arkadaş olmak istediklerini işaretle. Yalnızca onlara arkadaşlık isteği gider, diğerlerine hiçbir şey gitmez.",
      send: "Arkadaşlık istekleri gönder",
    },
    unused: (count: number) => `${count} cihaz bir süredir görülmedi; hâlâ yeni mesajları okuyabilir.`,
    unusedWhere: "Kurtarma kelimelerin olan bir cihazdan kaldır.",
    review: "İncele",
    stillUse: () => "Hâlâ kullanıyorum",
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Arkadaşına sor",
    ask: {
      title: "Arkadaştan geri yükle",
      lead: "Yedeğini saklayan güvenilir bir arkadaşına sor: arkadaş kodunu gir ya da onu seç.",
      codeLabel: "Arkadaş kodu",
      friendsLabel: "Arkadaşların",
      send: "Sor",
      connecting: (name: string | null) => (name === null ? "Arkadaşına bağlanılıyor…" : `${name} ile bağlantı kuruluyor…`),
      found: (name: string | null) => (name === null ? "Yedeğin bulundu" : `Yedeğin ${name} kişisinde`),
      restoring: "Arkadaşların ve Space'lerin geri yükleniyor…",
      back: (contacts: number, spaces: number) => `${contacts} arkadaş, ${spaces} Space geri geldi.`,
      reason: {
        incomplete: "Bazı kayıtlar henüz geri yüklenemedi. Şifreli kopyayı sakladık. Cihazların eşitlendikten sonra tekrar dene.",
        no_copy: "Bu arkadaşta yedeğin yok. Başka bir arkadaşını dene.",
        unreachable: "Bu arkadaşa ulaşılamadı. Yappers'ı açmasını iste, sonra tekrar dene.",
        invalid_code: "Bu kod çalışmadı. Kontrol et ya da başka bir arkadaşla dene.",
        needs_unlock: "Yedeğin bulundu. Geri yüklemek için kilidi aç.",
      } as Record<string, string>,
      settingsEntry: "Yedeğimi ara",
      merge: {
        title: "Eksikler eklensin mi?",
        description: "Yedekten yalnızca bu cihazda olmayanlar gelir, buradan hiçbir şey silinmez. Sonradan çıkardığın arkadaşlar ve ayrıldığın Space'ler öyle kalır.",
        confirm: "Eksikleri ekle",
        keptBy: "Saklayan",
        friends: "Arkadaşlar",
        spaces: "Space'ler",
        settings: "Ayarlar",
        nothingTitle: "Bu yedekte yeni bir şey yok",
        nothingDetail: "İçindeki her şey bu cihazda zaten var.",
        added: (friends: number, spaces: number, settings: number) => {
          const parts = [
            friends > 0 ? `${friends} arkadaş` : null,
            spaces > 0 ? `${spaces} Space` : null,
            settings > 0 ? `${settings} ayar` : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Yedek birleştirildi" : `${parts.join(", ")} eklendi`;
        },
      },
      summary: {
        searching: "Arkadaşlarında hâlâ aranıyor",
        restoring: "Geri yükleniyor…",
        waiting: "Bulundu, seni bekliyor",
        restored: "Geri yüklendi",
        not_found: "Henüz bulunamadı",
      },
    },
  },
  orbitLabel: "Bağlantı yörüngesi: ortada bu cihaz, her bağlantı kendi yörüngesinde",
  orbitRelayVia: (host: string) => `Relay · ${host}`,
  orbitDirect: "Doğrudan",
  orbitOffline: "Çevrimdışı",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Relay sunucusu · ${host}`,
  networkThisDevice: "Bu cihaz",
  networkDevice: "Cihaz",
  networkHomeRelay: "Ana sunucu",
  networkPrivacy: "Gizli mod",
  networkPrivacyState: (on: boolean) => on ? "Açık" : "Kapalı",
  networkLinks: "Bağlantılar",
  networkLinksValue: (direct: number, relayed: number) => `${direct} doğrudan · ${relayed} relay üzerinden`,
  activityTitle: "Etkinlik",
  mapInfoLabel: "Cihaz haritası hakkında",
  hudYou: "Sen",
  hudAbstract: "Konumlar soyut · IP yok",
  legendDirect: "Doğrudan",
  legendRelay: "Relay üzerinden",
  logTyping: "yazıyor",
  error: (code: string): string => commandErrorMessage("tr", code, "devices.error"),
};
