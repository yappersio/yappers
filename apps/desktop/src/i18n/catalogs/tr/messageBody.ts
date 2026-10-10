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
    confirmDescription: "Varsayılan tarayıcında açılır. Yappers bağlantının nereye gittiğini denetleyemez. Yalnızca güvendiğin sitelerin bağlantılarını aç.",
    confirmLabel: "Bağlantıyı aç",
    openFailed: "Bağlantı açılamadı.",
    asciiForm: (host) =>
      `Ad, başka harflere benzeyebilen harflerle yazılmış. Tarayıcılar bunu ${host} olarak görür.`,
    credentials:
      "Bu adreste sitenin önünde bir kullanıcı adı var. Site, “@” işaretinden sonra gelen kalın kısımdır.",
    trustLabel: (host) => `${host} sitesine güven`,
    trustDescription:
      "Bu siteye giden bağlantılar sormadan açılır. Bunu Ayarlar > Gizlilik bölümünden geri alabilirsin.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Space davet bağlantısı",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Space daveti",
    kind: (kind) => (kind === "invite" ? "Kişisel davet bağlantısı" : "Space katılım bağlantısı"),
    waiting: "Bu davet aranıyor…",
    members: (count) => `${count} üye`,
    online: (count) => `${count} çevrimiçi`,
    invitedBy: (name, kind) => (kind === "invite" ? `Davet eden: ${name}` : `Paylaşan: ${name}`),
    needsApproval: "Katılmak için onay gerekir",
    expires: (when) => `Süresi ${when} doluyor`,
    join: "Katıl",
    open: "Aç",
    retry: "Yeniden dene",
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
      unreachable: "Denetlemek için kimseye ulaşılamadı.",
      needsUpdate: "Paylaşan cihaz bunun için Yappers'ı güncellemeli.",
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
    retry: "Yeniden dene",
    playVideo: "Videoyu oynat",
    playAudio: "Sesi oynat",
    loadPlayer: "Spotify oynatıcısını yükle",
    providerTitle: (provider) => `${provider} oynatıcısı`,
    providerPlayer: (provider) => `${provider} oynatıcısı`,
    loadingMedia: "Medya yükleniyor…",
    mediaTooLarge: "Bu medya 32 MiB oynatma sınırını aşıyor. Tarayıcında aç.",
    mediaUnsupported: "Bu medya burada oynatılamıyor. Tarayıcında aç.",
    mediaUnavailable: "Medya yüklenemedi. Yeniden dene veya tarayıcında aç.",
    twitchUnsupported: "Twitch bu uygulamanın adresinde gömülü oynatılamıyor. Tarayıcında aç.",
    spotifyManualPlay: "Spotify, yüklendikten sonra kendi oynatıcısındaki Oynat düğmesine basmanı gerektirir.",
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
    retry: "Yeniden dene",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Bağlantı önizlemeleri",
    groupDescription: "Bu cihazda saklanır. Bir mesajdaki bağlantılara basmadan önce neler yapabileceği.",
    previews: "Bağlantı önizlemelerini yükle",
    previewsDescription:
      "Görselleri, oynatıcı küçük resimlerini ve başlıklarını, Space davet ayrıntılarını getir. Bu istekler IP adresini siteye veya davet eden cihaza gösterir. Bu kapalıyken de oynatıcılar yalnızca basıldığında yüklenir.",
    trustedTitle: "Güvenilen siteler",
    trustedDescription: "Bu sitelere giden bağlantılar sormadan açılır.",
    trustedEmpty: "Henüz güvenilen site yok. Bir bağlantı açılmak için sorduğunda “Güven”i seç.",
    untrust: (host) => `${host} sitesine güvenmeyi bırak`,
    untrustConfirmTitle: (host) => `${host} güvenilir sitelerden kaldırılsın mı?`,
    untrustConfirmDescription: "Bu sitedeki bağlantılar bu cihazda açılmadan önce sorulacak.",
    untrustConfirmAction: "Güvenilen siteyi kaldır",
  },
};
