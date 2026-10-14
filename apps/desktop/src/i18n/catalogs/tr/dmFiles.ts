import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";




/** Doğrudan mesajlardaki dosyalar (test turu 1, T29h): yazma alanı, dosya kartı ve hata nedenleri. */
export const dmFilesMessages: MessageCatalog["dmFiles"] = {
  // The composer.
  attachFiles: "Dosya ekle",
  captionTooLarge: "Açıklamayı 8.192 bayt sınırına sığacak şekilde kısalt.",

  // A file's card.
  download: "İndir",
  downloading: "İndiriliyor…",
  cancelDownload: "İndirmeyi iptal et",
  retryDownload: "Yeniden dene",
  save: "Kaydet…",
  saving: "Kaydediliyor…",
  saved: (destination: string) => `${destination} konumuna kaydedildi`,
  savedOffline: "Çevrimdışı kayıtlı",

  // The pending row of a send with files.
  pendingFilesLabel: "Gönderilen dosyalar",

  errorMessage: (code: string): string => commandErrorMessage("tr", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("tr", code, "dmFiles.sendFailed"),
};
