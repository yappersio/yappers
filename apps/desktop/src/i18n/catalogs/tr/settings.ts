import type { ContentResourceSettings } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const settingsMessages: MessageCatalog["settings"] = {
  routeTitle: "Ayarlar",
  changeSection: "Ayarlar bölümünü değiştir",
  groupAccount: "Hesap",
  groupExperience: "Deneyim",
  groupNetwork: "Ağ",
  groupSystem: "Sistem",
  sectionProfile: "Profil",
  sectionAppearance: "Görünüm",
  sectionLanguage: "Dil",
  sectionPrivacy: "Gizlilik",
  sectionContribution: "İçerik katkısı",
  sectionNetwork: "Aktarma sunucuları",
  sectionDevices: "Cihazlar ve yetki",
  sectionAbout: "Hakkında",
  sectionVoice: "Ses",
  scopeAccount: "Hesap",
  scopeDevice: "Bu cihaz",
  scopeContribution: "Katkı ilkesi",
  languageSectionTitle: "Dil ve bölge",
  languageDescription: "Bu cihazın kullandığı dil ve bölgesel biçimlendirme.",
  languagePickerLabel: "Arayüz dilini seç",
  languageSystem: (resolved: string): string => `Sistem varsayılanı (${resolved})`,
  languageAppliesImmediately: "Yalnızca bu cihazda, hemen uygulanır.",
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profil",
  profileDescription:
    "İmzalı hesap bilgileri, ilişki gizlilik sınırına göre gösterilir.",
  profileSaved:
    "Profil yerel olarak kaydedildi. Bu, uzak eşlerin onu gördüğünü kanıtlamaz.",
  profileRefreshPending:
    "Profil güncellemesi uygulanmış olabilir. Geçerli hesap durumu yenilendi.",
  profileRefreshFailed:
    "Profil güncellemesi uygulanmış olabilir, ancak geçerli hesap durumu yenilenemedi.",
  profileStale:
    "Bu taslak açıkken profil değişti. Kaydetmeden önce taslağı sıfırla.",
  resetDraft: "Taslağı sıfırla",
  statusNotPresence:
    "Durum, kabul edilmiş kişilerle paylaşılan profil metnidir. Canlı çevrimiçi bilgisi değildir.",
  appearanceTitle: "Görünüm",
  appearanceDescription:
    "Bir görünüm seç ve korumadan önce Hub'ın nasıl hissettirdiğini önizle. Sistem erişilebilirlik ayarları üst sınır olmaya devam eder.",
  renderingTitle: "Görüntüleme",
  material: "Materyal",
  materialGlass: "Cam",
  materialTinted: "Tonlu",
  materialSolid: "Katı",
  materialDescription:
    "Cam yüzeylerin nasıl göründüğü. Azaltılmış saydamlık ve zorlanmış renkler her zaman Katı kullanır.",
  motion: "Hareket",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  motionDescription: "Hub'ın ne kadar hareket kullandığı.",
  portals: "Portal geçişleri",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",
  portalsDescription: "Space'ler arası geçişin nasıl oynatıldığı.",
  playPreview: "Oynat",
  portalPreviewLabel: "Portal önizlemesi",
  ambientEffects: "Ortam efektleri",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",
  ambientDescription: "Arka plan hareketi: dünya kayması, bulutlar, parıltılar.",
  density: "Yoğunluk",
  densityComfortable: "Rahat",
  densityCompact: "Kompakt",
  densityDescription: "Liste ve satırların aralığı.",
  homePlace: "Ana mekan",
  homePlaceDescription: "Ana Sayfa'nın gösterdiği mekan. Yalnızca bu cihazda saklanır.",
  homePlaceIstanbul: "İstanbul",
  homePlaceTokyo: "Tokyo",
  homePlaceGenerated: (variant: number): string => `Üretilmiş sahne ${variant}`,
  autoTunedNote: "Bu cihazın grafikleri için seçildi.",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Önizlemeyi iptal et",
  previewBarLabel: "Önizleme",
  previewNote: "Değişiklikleri önizliyorsun. Koru; yoksa bu sayfadan çıkınca geri alınır.",
  resetAppearance: "Görünümü sıfırla",
  resetAppearanceConfirmTitle: "Görünüm sıfırlansın mı?",
  resetAppearanceConfirmBody:
    "Bu, bu cihazdaki her görünüm ayarını varsayılanlarına döndürür.",
  resetAppearanceConfirmAction: "Sıfırla",
  appearanceSaveError: "Görünüm bu cihazda kaydedilemedi.",
  notSet: "Ayarlanmadı",
  privacyTitle: "Kimlik ve gizlilik",
  privacyDescription:
    "Hesap herkese açık anahtarı kimliktir; görünen adlar global olarak benzersiz değildir.",
  privacyRootTitle: "Kök tohum",
  privacyRoot:
    "Kök tohum hesabı yönetir. Normal cihaz işlemleri cihaz anahtarlarını kullanır.",
  privacyRestoreTitle: "Tohumla geri yükleme",
  privacyRestore:
    "Tohumla geri yükleme kimliği korur; geçmişi veya yedeği garanti etmez.",
  privacyRelationshipTitle: "Kişiler",
  privacyRelationship:
    "Hakkında ve durum, kabul edilmiş kişi verileridir. Kabulden önceki kimlik sınırlı kalır.",
  contributionTitle: "İçerik katkısı",
  contributionDescription:
    "Doğrulanmış şifreli içeriği depolamak ve sunmak için yerel sınırlar.",
  contributionBoundary:
    "Hub, bu sınırlar dahilinde doğrulanmış şifreli içeriği depolayabilir ve sunabilir. Bu kontroller düz metni ifşa etmez ve dosya seçmez, göndermez, indirmez veya sabitlemez.",
  contributionSaved: "Katkı ilkesi kaydedildi.",
  contributionRefreshPending:
    "İlke uygulanmış olabilir. Düzenlemeye devam etmeden önce geçerli ilke tekrar alındı.",
  devicesTitle: "Cihazlar ve yetki",
  devicesDescription:
    "Cihaz nesilleri ve kök yönetici kullanılabilirliği geçerli hesap projeksiyonundan gelir.",
  manageDevices: "Cihazları yönet",
  voiceTitle: "Ses",
  voiceDescription:
    "Space ses kanallarının kullandığı mikrofon ve hoparlör ile nasıl konuştuğun. Yalnızca bu cihazda saklanır.",
  voiceKeyboardTitle: "Klavye",
  aboutTitle: "Hakkında",
  aboutDescription:
    "Yalnızca yerel projeksiyon bilgileri. Bu değerler bir sürüm veya sağlık iddiası değildir.",
  schemaVersion: "Şema sürümü",
  supportedSchemaVersion: "Desteklenen şema sürümü",
  storeOpen: "Depo açık",
  contentDegraded: "İçerik deposu bozulmuş",
  coarseNetwork: "Yerel ağ hizmeti durumu",
  fontsTitle: "Yazı tipleri",
  fontLicensesTrigger: "Üçüncü taraf yazı tipi lisansları (Monda, Fira Code)",
  yes: "Evet",
  no: "Hayır",
  sharingTitle: "Paylaşım",
  usageTitle: "Kullanım",
  reshare: "Yeniden paylaşım",
  pause: "Duraklat",
  pauseDetail: "Yeni aktarımları beklet",
  resources: "Kaynaklar",
  diskLimit: "Disk sınırı",
  contentLimit: "İçerik sınırı",
  concurrentTransfers: "Eşzamanlı aktarımlar",
  uploadRate: "Yükleme hızı",
  retention: "Saklama süresi",
  conditions: "Koşullar",
  network: "Ağ",
  battery: "Pil",
  diskUsage: "Disk kullanımı",
  content: "İçerik",
  requireAllowed: "Yalnızca izin verildiğinde",
  allowUnknown: "Bilinmediğinde izin ver",
  allowConstrained: "Kısıtlıyken izin ver",
  signal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "İzin verildi";
      case "constrained":
        return "Kısıtlı";
      case "unknown":
        return "Bilinmiyor";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Katkıya izin verildi";
      case "disabled":
        return "Katkı devre dışı";
      case "paused":
        return "Katkı duraklatıldı";
      case "bandwidth_limit":
        return "Bant genişliği sınırına ulaşıldı";
      case "network_constrained":
        return "Ağ koşulları bekleniyor";
      case "battery_constrained":
        return "Pil koşulları bekleniyor";
      case "disk_limit":
        return "Disk sınırına ulaşıldı";
      case "content_count_limit":
        return "İçerik sınırına ulaşıldı";
      case "serve_concurrency_limit":
        return "Aktarım sınırına ulaşıldı";
    }
  },
  error: (code: string): string => {
    if (code === "content_resource_policy_refresh_pending") {
      return "Ayarlar kaydedildi, ancak geçerli durum okunamadı.";
    }
    return code === "content_resource_policy_failed"
      ? "Kaynak ilkesi kaydedilemedi."
      : "İçerik ayarları yüklenemedi.";
  },
};
