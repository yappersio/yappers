// Kurtarma akışı ve Ayarlar > Depolama'daki eski veriler (tasarım: data-recovery-mode.md).
// Sunucunun kategori etiketleri ve notları İngilizce veridir, gösterilmez; metinler buradan gelir.
import type { MessageCatalog } from "../../types";

export const salvageMessages: MessageCatalog["salvage"] = {
  offerTitle: "Eski verilerini kurtar",
  offerStep: "Eski verilerin kenarda saklanır. Hiçbir şey silinmedi.",
  offerDetail:
    "Kurtarma eski klasörü değiştirmeden okur. Klasör, Ayarlar > Depolama'dan silene kadar durur.",
  recover: "Verileri kurtar",
  notNow: "Şimdi değil",
  scanTitle: "Eski verilerin okunuyor",
  scanning: "Eski verilerin okunuyor…",
  scanningDetail: "Eski klasör yalnızca okunur. Bu biraz sürebilir.",
  foundTitle: "Bulduklarımız",
  foundResult: "Geri getirilecekleri seç.",
  importingTitle: "Verilerin geri getiriliyor",
  importingStep: (done: string) => `${done} bölüm tamamlandı.`,
  importingHint: "Bu sürerken Yappers'ı kullanmaya devam edebilirsin.",
  importSelected: "Seçilenleri kurtar",
  requiredLabel: "Gerekli",
  stateAvailable: "Kullanılabilir",
  stateRecovered: "Kurtarıldı",
  stateAnotherVersion: "Başka bir sürümle yazılmış, okunamıyor",
  stateUnreadable: "Okunamadı",
  stateNotFound: "Eski verilerde yok",
  stateNeedsAccountKey: "Hesap anahtarı gerekiyor",
  stateNeedsOldDeviceKey: "Eski cihaz anahtarı gerekiyor",
  stateAfterAccountRestored: "Hesap geri yüklendikten sonra",
  stateRead: (count: string) => `${count} okundu`,
  stateDamaged: (count: string) => `${count} bozuk satır atlanacak`,
  stateSkipped: (count: string) => `${count} atlandı`,
  stateMailbox: "Biletler cihaz değişiminden sonra yeniden verilir",
  categoryKeys: "Hesap ve cihaz anahtarları",
  categoryProfile: "Profil",
  categoryFriends: "Arkadaşlar",
  categoryBlocks: "Engellenen ve yok sayılan kişiler",
  categorySpaces: "Space'ler",
  categoryDmHistory: "DM geçmişi",
  categoryMailbox: "Posta kutusu biletleri",
  categoryBackupBuddies: "Yedek arkadaşları",
  categoryHeldCopies: "Arkadaşlar için tuttuğun yedekler",
  categorySettings: "Ayarlar",
  categorySentFiles: "Gönderdiğin dosyalar",
  passwordLabel: "Eski uygulama parolası",
  passwordDescription: "Eski verileri bu cihazda koruyan parola.",
  rootMissingTitle: "Hesap anahtarı bu cihazda değil",
  rootMissingDetail:
    "Bu cihazda kendi anahtarı var ama hesap anahtarı hiç burada saklanmamış. Hesabı kurtarma kelimelerinle geri yükle ya da başka bir cihazla eşleştir.",
  rootMissingLocal: "O zamana kadar yalnızca ayarlar kurtarılabilir.",
  rootMissingAccount: "Mesajlar, dosyalar ve ayarlar yine de kurtarılabilir.",
  skip: "Atla",
  skipTitle: "Kurtarma durdurulsun mu?",
  skipDetail:
    "Eski verilerin klasöründe kalır. Daha sonra Ayarlar > Depolama'dan kurtarabilirsin.",
  skipConfirm: "Kurtarmayı durdur",
  keepRecovering: "Kurtarmaya devam et",
  doneTitle: "Kurtarma bitti",
  doneLead: "Eski verilerin, sen silene kadar ayrı bir klasörde saklanır.",
  doneDeleteHint: "Ayarlar > Depolama'dan silebilirsin.",
  summary: (read: string, damaged: string, skipped: string): string => {
    const parts = [`${read} öğe kurtarıldı.`];
    if (damaged !== "0") parts.push(`${damaged} bozuk satır atlandı.`);
    if (skipped !== "0") parts.push(`${skipped} öğe atlandı.`);
    return parts.join(" ");
  },
  failedTitle: "Kurtarma durdu",
  failedDetail: "Tamamlanan bölümler korunur. Kalanları kurtarmak için tekrar dene.",
  retryRemaining: "Tekrar dene",
  stoppedTitle: "Kurtarma durdu",
  stoppedLead:
    "Eski verilerin hâlâ kenarda. Daha sonra Ayarlar > Depolama'dan kurtarabilirsin.",
  unavailableTitle: "Eski veri bulunamadı",
  unavailableLead: "Bu cihazda kurtarılacak eski veri klasörü yok.",
  failureGeneric: "Kurtarma tamamlanamadı. Tekrar dene.",
};
