import type { MessageCatalog } from "../../types";

/** Bir mesajın metninin görünümü (test turu 1, dalga 4): biçimlendirme, bağlantılar, anmalar, Space davet kartları, bağlantı önizlemeleri ve yanıtın alıntıladığı satır; bir de bağlantıları ve önizlemeleri yöneten Ayarlar > Gizlilik grubu. */
export const messageBodyMessages: MessageCatalog["messageBody"] = {
  markup: {
    spoilerHidden: "Spoiler, gizli. Göstermek için bas.",
    codeLabel: (language) => (language === null ? "Kod" : `Kod, ${language}`),
    copyCode: "Kodu kopyala",
    codeCopied: "Kopyalandı",
    codeCopyFailed: "Kod kopyalanamadı.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "Bu bağlantı açılsın mı?",
    confirmDescription: "Tarayıcında açılır. Yappers bağlantının nereye gittiğini kontrol edemez; yalnızca güvendiğin siteleri aç.",
    confirmLabel: "Bağlantıyı aç",
    openFailed: "Bağlantı açılamadı.",
    asciiForm: (host) =>
      `Adda başka harflere benzeyen harfler var. Tarayıcı bunu ${host} olarak görür.`,
    credentials:
      "Bu adreste sitenin önünde bir kullanıcı adı var. Asıl site “@” işaretinden sonraki kalın kısım.",
    trustLabel: (host) => `${host} sitesine güven`,
    trustDescription:
      "Bu sitenin bağlantıları sormadan açılır. Ayarlar > Gizlilik'ten geri alabilirsin.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Space davet bağlantısı",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Space daveti",
    kind: (kind) => (kind === "invite" ? "Kişisel davet bağlantısı" : "Space katılım bağlantısı"),
    waiting: "Davet yükleniyor…",
    members: (count) => `${count} üye`,
    online: (count) => `${count} çevrimiçi`,
    invitedBy: (name, kind) => (kind === "invite" ? `Davet eden: ${name}` : `Paylaşan: ${name}`),
    needsApproval: "Katılmak için onay gerekir",
    expires: (when) => `Süresi ${when} doluyor`,
    join: "Katıl",
    open: "Aç",
    retry: "Tekrar dene",
    joinLabel: (name) => `Katıl: ${name}`,
    openLabel: (name) => `Aç: ${name}`,
    member: "Üyesin",
    states: {
      expired: "Süresi doldu",
      revoked: "İptal edildi",
      notForYou: "Sana ait değil",
      invalid: "Geçersiz",
      unreachable: "Ulaşılamıyor",
      needsUpdate: "Güncelleme gerekli",
    },
    details: {
      expired: "Bu davetin süresi dolmuş.",
      revoked: "Davet geri alınmış.",
      notForYou: "Bu davet başka biri için hazırlanmış.",
      invalid: "Bu geçerli bir davet bağlantısı değil.",
      unreachable: "Kontrol için kimseye ulaşılamadı.",
      needsUpdate: "Paylaşan kişinin Yappers'ı güncellemesi gerekiyor.",
    },
  },

  // Embeds under a message: images, YouTube videos and video links.
  embed: {
    openImage: (name) => `${name} görselini aç`,
    loadingImage: "Görsel yükleniyor…",
    failures: {
      unavailable: "Görsel yüklenemedi.",
      tooLarge: "Görsel önizleme için çok büyük.",
      failed: "Görsel gösterilemedi.",
    },
    retry: "Tekrar dene",
    playVideo: "Videoyu oynat",
    playAudio: "Sesi oynat",
    loadPlayer: "Spotify oynatıcısını yükle",
    providerTitle: (provider) => `${provider} oynatıcısı`,
    providerPlayer: (provider) => `${provider} oynatıcısı`,
    loadingMedia: "Medya yükleniyor…",
    mediaTooLarge: "Bu medya 32 MB sınırını aşıyor. Tarayıcında aç.",
    mediaUnsupported: "Bu medya burada oynatılamıyor. Tarayıcında aç.",
    mediaUnavailable: "Medya yüklenemedi. Tekrar dene ya da tarayıcında aç.",
    twitchUnsupported: "Twitch burada oynatılamıyor. Tarayıcında aç.",
    spotifyManualPlay: "Spotify yüklenince kendi oynatıcısındaki Oynat'a bas.",
    stopVideo: "Durdur",
    openInBrowser: "Tarayıcıda aç",
    playingInWindow: "Kendi penceresinde oynuyor",
  },

  // The line above a reply.
  reply: {
    deleted: "Asıl mesaj silindi",
    missing: "Asıl mesaj kullanılamıyor",
    attachment: "Ek",
    noText: "Mesaj",
    quoteLabel: (author, excerpt) => `${author} kişisine yanıt: ${excerpt}. Mesaja git.`,
    jumpFurther: "Bu mesaj daha geride.",
    keepLoading: "Yüklemeye devam et",
    jumpMissing: "Bu mesaj artık burada değil.",
    jumpFailed: "Bu mesaj açılamadı.",
    retry: "Tekrar dene",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Bağlantı önizlemeleri",
    groupDescription: "Mesajlardaki bağlantılara basmadan önce ne yüklensin. Bu cihazda saklanır.",
    previews: "Bağlantı önizlemelerini yükle",
    previewsDescription:
      "Görselleri, video kapaklarını, başlıkları ve Space davet bilgilerini yükle. Bu, IP adresini siteye ya da davet eden cihaza gösterir. Oynatıcılar her zaman ancak basınca yüklenir.",
    trustedTitle: "Güvenilen siteler",
    trustedDescription: "Bu sitelere giden bağlantılar sormadan açılır.",
    trustedEmpty: "Güvenilen site yok. Bir bağlantı açarken “Güven”i seçebilirsin.",
    untrust: (host) => `${host} sitesine güvenmeyi bırak`,
    untrustConfirmTitle: (host) => `${host} güvenilir sitelerden kaldırılsın mı?`,
    untrustConfirmDescription: "Bu sitenin bağlantıları açılmadan önce yine sorulur.",
    untrustConfirmAction: "Güvenilen siteyi kaldır",
  },
};
