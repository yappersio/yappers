import type { MessageCatalog } from "../../types";

import { messagesMessages } from "./messages";
import { scopedSpacesMessages } from "./scopedSpaces";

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

  errorMessage: (code: string): string => {
    switch (code) {
      case "dm_attachment_sender_unreachable":
        return "Dosya şu an gönderenin cihazlarından indirilemiyor.";
      case "dm_attachment_sender_device_gone":
        return "Dosya kaldırılmış gönderen cihazdan indirilemez.";
      case "dm_attachment_transfer_failed":
        return "İndirme yarıda kesildi.";
      case "peer_needs_update":
        return "Gönderen bunun için Yappers'ı güncellemeli.";
      case "dm_attachment_network_unavailable":
        return "Bu cihazda ağ şu an kullanılamıyor.";
      case "dm_attachment_storage_unavailable":
        return "Bu cihaz dosyayı okuyamadı ya da kaydedemedi.";
      case "dm_attachment_contact_unavailable":
        return "Bu kişiyle artık dosya alışverişi yapamazsın.";
      case "dm_attachment_not_found":
        return "Bu mesaj artık bu cihazda değil.";
      case "dm_attachment_not_downloaded":
        return "Dosyayı açmadan önce indir.";
      case "dm_attachment_preview_too_large":
        return "Dosya önizlemek için çok büyük; açmak için kaydet.";
      case "dm_attachment_corrupt":
        return "Dosya bütünlük kontrolünü geçemediği için açılamıyor.";
      case "dm_attachment_text_too_long":
        return "Açıklama 8.192 bayt sınırını aşıyor.";
      case "dm_attachment_invalid_input":
        return "Bu dosyaları kullanmak için yeniden ekle.";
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
        return "Göndermeden önce bu dosyaları yeniden ekle.";
      case "dm_attachment_contact_unavailable":
        return "Bu kişiye artık dosya gönderemezsin.";
      case "dm_attachment_storage_unavailable":
        return "Dosyalar okunamadı ya da saklanamadı; dosyaları ve boş yeri kontrol et.";
      case "dm_attachment_text_too_long":
        return "Açıklama 8.192 bayt sınırını aşıyor.";
      case "dm_attachment_invalid_input":
        return "Göndermeden önce bu dosyaları yeniden ekle.";
      case "dm_attachment_internal":
        return "Bu cihazda bir şeyler ters gitti; yeniden dene.";
      default:
        return messagesMessages.sendFailed(code);
    }
  },
};
