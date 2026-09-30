import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  startupSchemaTitle: "Bu sürüm verilerini açamıyor",
  startupStoreTitle: "Yerel veriler okunamadı",
  startupBackendTitle: "Hub'ın hizmeti yanıt vermiyor",
  accountRequired: "Bu cihazın kurtarılması gerekiyor",
  accountDetail: "Hub, bu cihazın geçerli durumundan normal hesap işlemlerini yetkilendiremiyor.",
  normalActionsBlocked:
    "Hesap hazır olduğunu bildirene kadar mesajlar, Space'ler ve cihaz değişiklikleri kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
  wordsCopy: "Kopyala",
  wordsCopyLabel: "Kurtarma kelimelerini kopyala",
  wordsCopied: "Kopyalandı",
  wordsSave: "Kaydet",
  wordsSaveLabel: "Kurtarma kelimelerini dosyaya kaydet",
  wordsCopiedNote:
    "Kopyalandı. Kelimeler, sonra başka bir şey kopyalanmadıysa 60 saniye sonra panodan silinir. Pano geçmişi tutan bir araç yine de bir kopya saklayabilir.",
  wordsCopyFailed: "Kelimeler kopyalanamadı. Onları seçip kendin kopyala.",
  wordsSaved: (destination: string) =>
    `${destination} konumuna kaydedildi. Dosyayı çevrimdışı tut.`,
  wordsSaveFailed: (code: string): string => {
    switch (code) {
      case "save_file_busy":
        return "Bir kaydetme penceresi zaten açık. Önce onu bitir, sonra yeniden dene.";
      case "save_file_write_failed":
        return "Dosya yazılamadı. Kaydedebileceğin bir yer seç, örneğin Belgeler klasörü.";
      case "save_file_unavailable":
        return "Burada dosya kaydetme kullanılamıyor.";
      case "recovery_words_invalid":
        return "Bu kelimeler geçerli bir kurtarma ifadesi olmadığı için kaydedilemez.";
      default:
        return "Kelimeler kaydedilemedi. Yeniden dene.";
    }
  },
  wordsFileHeader:
    "Hub kurtarma kelimeleri. Bu dosyayı güvende tut ve kimseyle paylaşma: bu kelimelere sahip olan herkes hesabını ele geçirebilir.",
};
