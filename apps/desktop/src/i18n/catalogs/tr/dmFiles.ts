import type { MessageCatalog } from "../../types";

import { messagesMessages } from "./messages";
import { scopedSpacesMessages } from "./scopedSpaces";

/** Doğrudan mesajlardaki dosyalar (test turu 1, T29h): yazma alanı, dosya kartı ve hata nedenleri. */
export const dmFilesMessages: MessageCatalog["dmFiles"] = {
  // The composer.
  attachFiles: "Dosya ekle",
  captionTooLarge: "Dosyalı bir açıklama en fazla 8.192 bayt olabilir. Göndermek için kısalt.",

  // A file's card.
  download: "İndir",
  downloading: "İndiriliyor…",
  retryDownload: "Yeniden dene",
  save: "Kaydet…",
  saving: "Kaydediliyor…",
  saved: (destination: string) => `${destination} konumuna kaydedildi`,
  savedOffline: "Çevrimdışı kayıtlı",

  // The pending row of a send with files.
  pendingFilesLabel: "Gönderilen dosyalar",

  errorMessage: (code: string): string => {
    switch (code) {
      case "dm_attachment_sender_unreachable":
        return "Gönderenin cihazı çevrimdışı; daha sonra yeniden dene.";
      case "dm_attachment_sender_device_gone":
        return "Bu dosyayı tutan cihaz artık göndericinin cihazlarından biri değil. İndirilemez.";
      case "dm_attachment_transfer_failed":
        return "İndirme yarıda kesildi. Yeniden dene; kaldığı yerden sürer.";
      case "dm_attachment_network_unavailable":
        return "Bu cihazda ağ kapalı. Aç, sonra yeniden dene.";
      case "dm_attachment_storage_unavailable":
        return "Bu cihaz dosyayı okuyamadı ya da saklayamadı. Boş yeri kontrol et, sonra yeniden dene.";
      case "dm_attachment_contact_unavailable":
        return "Bu kişiyle artık dosya alışverişi yapamazsın.";
      case "dm_attachment_not_found":
        return "Bu mesaj artık bu cihazda değil.";
      case "dm_attachment_not_downloaded":
        return "Bu dosya henüz bu cihazda değil. Önce indir.";
      case "dm_attachment_preview_too_large":
        return "Bu dosya önizlemek için çok büyük. Onun yerine kaydet.";
      case "dm_attachment_corrupt":
        return "Dosya, mesajın söylediğiyle uyuşmuyor; kullanılamaz.";
      case "dm_attachment_text_too_long":
        return "Açıklama çok uzun. En fazla 8.192 bayt olabilir.";
      case "dm_attachment_invalid_input":
        return "Bu dosyalar kullanılamaz. Yeniden ekle.";
      case "dm_attachment_internal":
        return "Bu cihazda bir şeyler ters gitti.";
      default:
        return scopedSpacesMessages.errorMessage(code);
    }
  },

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => {
    switch (code) {
      case "space_attachment_selection_invalid":
      case "space_attachment_selection_expired":
        return "Bu dosyalar artık gönderilmeye hazır değil. Yeniden ekle.";
      case "dm_attachment_contact_unavailable":
        return "Bu kişiye artık dosya gönderemezsin.";
      case "dm_attachment_storage_unavailable":
        return "Dosyalar okunamadı ya da saklanamadı. Hâlâ yerlerinde olduklarını ve yeterli yer olduğunu kontrol edip yeniden dene.";
      case "dm_attachment_text_too_long":
        return "Açıklama çok uzun. En fazla 8.192 bayt olabilir.";
      case "dm_attachment_invalid_input":
        return "Bu dosyalar gönderilemez. Yeniden ekle.";
      case "dm_attachment_internal":
        return "Bu cihazda bir şeyler ters gitti. Yeniden dene.";
      default:
        return messagesMessages.sendFailed(code);
    }
  },
};
