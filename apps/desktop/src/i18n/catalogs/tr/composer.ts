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
  replyHintCancel: "iptal",
  replyStarted: (name: string) => `${name} kişisine yanıt veriliyor. Yanıtını yaz.`,
  replyStartedToSelf: "Kendi mesajına yanıt veriliyor. Yanıtını yaz.",
  replyDropsEditTitle: "Değişiklikler atılsın mı?",
  replyDropsEditDescription:
    "Düzenlediğin mesajda değişiklik yaptın. Başka bir mesaja yanıt vermek düzenlemeyi kapatır ve bu değişiklikleri atar.",
  replyDropsEditConfirm: "At ve yanıtla",

  discardSendTitle: "Bu mesaj atılsın mı?",
  discardSendDetail:
    "Gönderilmedi ve bu cihazda başka bir kopyası yok. Bu geri alınamaz.",
  discardSendConfirm: "Mesajı at",
  discardSendChanged: "Sen karar verirken bu mesaj değişti.",

  // Mentions (T22).
  mentionListLabel: "Bahsedebileceğin kişiler",
  mentionOnline: "Çevrimiçi",

  emojiSuggestionLabel: "Emoji \u00f6nerileri",

  // Files that are pasted or dropped (X4, B4).
  filesBusy: "Başka bir dosya işlemi hâlâ sürüyor. Birazdan yeniden dene.",
  filesNotWhileEditing: "Bir mesajı düzenlerken dosya eklenemez.",
  dropTitle: (count: number) =>
    count === 1 ? "Dosyayı mesajına eklemek için bırak" : `${count} dosyayı mesajına eklemek için bırak`,
  dropHint: (max: number) => `Bir mesaja en fazla ${max} dosya eklenebilir`,

  // A long text pasted into the composer.
  longTextTitle: "Dosya olarak gönderilsin mi?",
  longTextDescription: (characters: string) =>
    `Bunu yapıştırınca mesajın ${characters} karakter olur. Metin dosyası olarak gönderebilir ya da mesajda metin olarak bırakabilirsin.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `Bunu yapıştırınca mesajın ${characters} karakter olur; bir mesajın alabileceğinden (${limit}) fazla. Bunun yerine metin dosyası olarak gönder.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} karakter`,
  limitBytes: (count: string) => `${count} bayt`,
  longTextPreviewLabel: "Metnin başı",
  sendAsFile: "message.txt olarak gönder",
  keepAsText: "Metin olarak kalsın",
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
  emojiRetry: "Emojileri yeniden dene",
  emojiCategories: "Emoji kategorileri",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Ten rengi",
  emojiToneLabels: ["Varsay\u0131lan ten rengi", "A\u00e7\u0131k ten rengi", "Orta a\u00e7\u0131k ten rengi",
    "Orta ten rengi", "Orta koyu ten rengi", "Koyu ten rengi"],
  emojiVariants: "Varyantlar",
  emojiVariantsTitle: (name) => `${name} varyantlar\u0131`,
  emojiBack: "Emojilere d\u00f6n",
  emojiInspectHint: "Varyant se\u00e7",
  pickEmoji: (name: string) => `${name} ekle`,
};
