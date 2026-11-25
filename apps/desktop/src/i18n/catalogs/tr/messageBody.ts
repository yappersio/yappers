import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

/** Bir mesajın metninin görünümü (test turu 1, dalga 4): biçimlendirme, bağlantılar, anmalar, Space davet kartları, bağlantı önizlemeleri ve yanıtın alıntıladığı satır; bir de bağlantıları ve önizlemeleri yöneten Ayarlar > Gizlilik grubu. */
export const messageBodyMessages: MessageCatalog["messageBody"] = {
  unknownChannelChip: "#bilinmeyen-kanal",
  unknownChannelLabel: "Göremediğin bir kanal",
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
    confirmDescription: "Tarayıcında açılır. Yalnızca güvendiğin bağlantıları aç.",
    confirmLabel: "Bağlantıyı aç",
    openFailed: "Bağlantı açılamadı.",
    asciiForm: (host) =>
      `Adda başka harflere benzeyen harfler var. Tarayıcı bunu ${host} olarak görür.`,
    credentials:
      "Asıl site, “@” işaretinden sonraki kalın kısım.",
    trustLabel: (host) => `${host} sitesine güven`,
    trustDescription:
      "Bu sitenin bağlantıları sormadan açılır. Ayarlar > Gizlilik'ten geri al.",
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
    loadPreview: "Önizlemeyi yükle",
    loadHint: "Özel bağlantı. Önizlemesini yükle.",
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
    loadImage: "Görseli yükle",
    loadPreview: "Önizlemeyi yükle",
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
    mediaTooLarge: "Burada oynatmak için çok büyük. Tarayıcında aç.",
    mediaUnsupported: "Bu medya burada oynatılamıyor. Tarayıcında aç.",
    mediaUnavailable: "Medya yüklenemedi. Tekrar dene ya da tarayıcında aç.",
    twitchUnsupported: "Twitch burada oynatılamıyor. Tarayıcında aç.",
    spotifyManualPlay: "Spotify yüklenince kendi oynatıcısındaki Oynat'a bas.",
    stopVideo: "Durdur",
    openInBrowser: "Tarayıcıda aç",
    openLink: (title: string) => `${title} bağlantısını aç`,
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
    groupDescription: "Bağlantılara basmadan önce ne yüklensin.",
    previews: "Önizlemeleri yükle",
    previewsDescription:
      "Görselleri, başlıkları ve davet bilgilerini gösterir. Siteler IP adresini görebilir.",
    previewsPrivate:
      "Gizli modda bağlantı önizlemeleri kapalı. Yüklemek için Standart'a geç.",
    previewsUnavailable: "Bağlantı önizleme ayarları okunamadı.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("tr", code),
    trustedTitle: "Güvenilen siteler",
    trustedDescription: "Bu sitelere giden bağlantılar sormadan açılır.",
    trustedEmpty: "Güvenilen site yok. Bir bağlantı açarken “Güven”i seçebilirsin.",
    untrust: (host) => `${host} sitesine güvenmeyi bırak`,
    untrustConfirmTitle: (host) => `${host} güvenilir sitelerden kaldırılsın mı?`,
    untrustConfirmDescription: "Bu sitenin bağlantıları açılmadan önce yine sorulur.",
    untrustConfirmAction: "Güvenmeyi bırak",
  },
};
