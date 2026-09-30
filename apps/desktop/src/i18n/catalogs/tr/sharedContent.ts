import type { MessageCatalog } from "../../types";

/** Paylaşılan içerik paneli (test turu 1, T23): doğrudan bir sohbetin ya da Space kanalının medyası, dosyaları ve bağlantıları. */
export const sharedContentMessages: MessageCatalog["sharedContent"] = {
  // Opening and closing.
  open: "Paylaşılan medya, dosya ve bağlantılar",
  close: "Paylaşılan içeriği kapat",
  titleDm: (name: string) => `${name} ile paylaşılanlar`,
  titleChannel: (name: string) => `#${name} kanalında paylaşılanlar`,

  // Tabs and search.
  tabsLabel: "Paylaşılan içerik türü",
  media: "Medya",
  files: "Dosyalar",
  links: "Bağlantılar",
  searchLabel: (kind) => (kind === "links" ? "Bağlantılarda ara" : "Dosya adlarında ara"),
  searchPlaceholder: (kind) => (kind === "links" ? "Bağlantılarda ara" : "Adlarda ara"),
  clearSearch: "Aramayı temizle",

  // The lists.
  listLabel: (kind) =>
    kind === "media" ? "Paylaşılan fotoğraf ve videolar" : kind === "files" ? "Paylaşılan dosyalar" : "Paylaşılan bağlantılar",
  loading: "Paylaşılan içerik yükleniyor…",
  errorTitle: "Paylaşılan içerik yüklenemedi",
  retry: "Yeniden dene",
  emptyTitle: (kind) =>
    kind === "media" ? "Henüz fotoğraf ya da video yok" : kind === "files" ? "Henüz dosya yok" : "Henüz bağlantı yok",
  emptyDetail: (kind, scope) => {
    const where = scope === "dm" ? "Bu sohbette" : "Bu kanalda";
    return kind === "media"
      ? `${where} paylaşılan fotoğraf ve videolar burada görünür.`
      : kind === "files"
        ? `${where} paylaşılan dosyalar burada görünür.`
        : `${where} paylaşılan bağlantılar burada görünür.`;
  },
  noMatch: (query: string) => `Yüklenenlerde “${query}” ile eşleşen bir şey yok.`,
  keepLooking: "Aramaya devam et",
  lookingOlder: "Eski mesajlara bakılıyor…",
  moreFailed: "Sonraki bölüm yüklenemedi.",
  end: (scope) => (scope === "dm" ? "Bu sohbetteki her şey bu kadar." : "Bu kanaldaki her şey bu kadar."),

  // A row.
  showInChatFor: (name: string) => `${name} öğesini sohbette göster`,
  openFile: (name: string) => `${name} dosyasını aç`,
  downloadFile: (name: string) => `${name} dosyasını indir`,
  saveFile: (name: string) => `${name} dosyasını kaydet`,
  openLink: (url: string) => `${url} bağlantısını aç`,
  fromYou: "Sen",
  onDevice: "Bu cihazda",
  notOnDevice: "İndirilmedi",
  waiting: "Bekleniyor…",

  // Showing a message in the chat.
  jumpMissing: "Bu mesaj artık burada değil.",
  jumpFailed: "Bu mesaj açılamadı. Yeniden dene.",
  jumpFurther: "Bu mesaj daha geride.",
  keepLoading: "Yüklemeye devam et",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "Eski mesajlara bakıyorsun.",
  backToNewest: "En yeniye dön",

  // Opening a link.
  linkConfirmTitle: "Bu bağlantı açılsın mı?",
  linkConfirmDescription: "Varsayılan tarayıcında açılır. Hub bağlantının nereye gittiğini denetleyemez.",
  linkConfirmLabel: "Bağlantıyı aç",
  linkOpenFailed: "Bağlantı açılamadı.",
};
