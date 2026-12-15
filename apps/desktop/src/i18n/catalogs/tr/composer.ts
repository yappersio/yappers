import type { MessageCatalog } from "../../types";

const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Y\u00fczler ve duygular", "people-body": "\u0130nsanlar ve v\u00fccut",
  component: "Bile\u015fenler", "animals-nature": "Hayvanlar ve do\u011fa", "food-drink": "Yiyecek ve i\u00e7ecek",
  "travel-places": "Seyahat ve yerler", activities: "Etkinlikler", objects: "Nesneler",
  symbols: "Semboller", flags: "Bayraklar",
};

/** Mesaj yazmak (test turu 1, 4. dalga, yazma alanı): yanıt şeridi ve Yanıtla eylemleri, @bahsetme listesi, yapıştırılan ya da bırakılan dosyalar, dosya olarak gönderilen uzun metin ve emoji seçici. */
export const composerMessages: MessageCatalog["composer"] = {
  // A reply (T20).
  reply: "Yanıtla",
  replyingTo: (name: string) => `${name} kişisine yanıt`,
  replyingToSelf: "Kendine yanıt",
  replyAttachment: "Ek",
  cancelReply: "Yanıtı iptal et",
  replyKeyEscape: "Esc",
  replyHintCancel: "iptal etmek için",
  replyStarted: (name: string) => `${name} kişisine yanıt. Yanıtını yaz.`,
  replyStartedToSelf: "Kendi mesajına yanıt. Yanıtını yaz.",
  replyDropsEditTitle: "Değişiklikler atılsın mı?",
  replyDropsEditDescription:
    "Yanıtlarsan düzenleme kapanır, değişiklikler gider.",
  replyDropsEditConfirm: "At ve yanıtla",

  discardSendTitle: "Bu mesaj atılsın mı?",
  discardSendDetail:
    "Gönderilmedi ve bu cihazda başka kopyası yok. Geri alınamaz.",
  discardSendConfirm: "Mesajı at",
  discardSendFailed: "Mesaj atılamadı. Atmayı yeniden dene.",
  discardSendPending: "Mesaj atılıyor…",
  discardSendRetry: "Atmayı yeniden dene",
  discardSendChanged: "Bu arada mesaj değişti.",

  // Mentions (T22).
  mentionListLabel: "Bahsedebileceğin kişiler",
  channelListLabel: "Bahsedebileceğin kanallar",
  mentionOnline: "Çevrimiçi",

  emojiSuggestionLabel: "Emoji \u00f6nerileri",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) => `${count} kayıtlı mesaj bu sürümde okunamıyor`,
    description: "Gönderilene kadar yeni mesajların tutulduğu yeri kaplıyorlar. Seninkini göndermek için onları sil.",
    discard: "Onları sil",
    discarded: "Yer açıldı. Mesajını yeniden gönder.",
    discardFailed: "Silinemediler. Tekrar dene.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Önce başarısız mesajı yeniden dene veya sil. Dosyaların ve açıklaman burada duruyor.",
  preparingFile: "Dosya hazırlanıyor",
  filesBusy: "Başka bir dosya işlemi sürüyor. Birazdan tekrar dene.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "Bu dosyanın bilgileri silinemedi. Olduğu gibi gönderilsin mi?",
    description: (names: string) => `${names} yazarını, nereden geldiğini ve ne zaman oluşturulduğunu hâlâ gösterebilir.`,
    confirmLabel: "Olduğu gibi gönder",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "Tanılama bu sohbete eklensin mi?",
    description: "Uygulamanın raporu ve son günlüğü mesaja tek dosya olarak eklenir. Anahtarlar ve mesaj metinleri içinde yoktur.",
    confirmLabel: "Dosyayı ekle",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "Uygulamanın akıcılığı ölçülsün mü?",
    description: "Uygulama yaklaşık iki dakika boyunca her görünümü ve ana sayfaları kendi dolaşır, sonra bu sohbete bir rapor ekler. Raporda isim ya da mesaj yoktur.",
    confirmLabel: "Başlat",
    progressTitle: "Ölçüm sürüyor",
    cancel: "Durdur",
    cancelled: "Ölçüm durduruldu",
    saved: "Rapor kaydedildi",
    failed: "Ölçüm tamamlanamadı",
  },
  filesNotWhileEditing: "Mesaj düzenlenirken dosya eklenemez.",
  dropTitle: (count: number) =>
    count === 1 ? "Dosyayı mesajına eklemek için bırak" : `${count} dosyayı mesajına eklemek için bırak`,
  dropHint: (max: number) => `Bir mesaja en fazla ${max} dosya eklenebilir`,

  // A long text pasted into the composer.
  longTextTitle: "Dosya olarak gönderilsin mi?",
  longTextDescription: (characters: string) =>
    `Mesajın ${characters} karakter olur.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `Mesaj ${characters} karakter olur; sınır ${limit}. Dosya olarak gönder.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} karakter`,
  longTextPreviewLabel: "Metnin başı",
  sendAsFile: "Dosya olarak gönder",
  keepAsText: "Mesajda kalsın",
  dontPaste: "Yapıştırma",

  // The emoji picker (B4).
  emojiButton: "Emoji",
  emojiPickerLabel: "Emoji seçici",
  emojiSearchLabel: "Emoji ara",
  emojiSearchPlaceholder: "Emoji ara",
  emojiClearSearch: "Aramayı temizle",
  emojiRecent: "Son kullanılanlar",
  emojiAll: "Tüm emojiler",
  emojiResults: (count: number) => `${count} emoji`,
  emojiNone: "Buna uyan emoji yok.",
  emojiLoading: "Emojiler y\u00fckleniyor\u2026",
  emojiLoadFailed: "Emojiler y\u00fcklenemedi.",
  emojiRetry: "Emojileri tekrar yükle",
  emojiCategories: "Emoji kategorileri",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Ten rengi",
  emojiToneLabels: ["Varsay\u0131lan ten rengi", "A\u00e7\u0131k ten rengi", "Orta a\u00e7\u0131k ten rengi",
    "Orta ten rengi", "Orta koyu ten rengi", "Koyu ten rengi"],
  emojiVariantsTitle: (name) => `${name} seçenekleri`,
  emojiBack: "Emojilere d\u00f6n",
  pickEmoji: (name: string) => `${name} ekle`,
};
