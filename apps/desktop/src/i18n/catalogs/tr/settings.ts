import type { ContentResourceSettings } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const settingsMessages: MessageCatalog["settings"] = {
  routeTitle: "Ayarlar",
  changeSection: "Ayarlar bölümünü değiştir",
  groupAccount: "Hesap",
  groupExperience: "Deneyim",
  groupSystem: "Sistem",
  sectionGeneral: "Genel",
  sectionProfile: "Profil",
  sectionAppearance: "Görünüm ve hareket",
  sectionPrivacy: "Kimlik ve gizlilik",
  sectionContribution: "İçerik katkısı",
  sectionDesktop: "Masaüstü davranışı",
  sectionDevices: "Cihazlar ve yetki",
  sectionAbout: "Hakkında ve tanılama",
  sectionVoice: "Ses",
  scopeAccount: "Hesap",
  scopeDevice: "Bu cihaz",
  scopeContribution: "Katkı ilkesi",
  generalTitle: "Genel",
  generalDescription: "Geçerli ürün özellikleri ve yerel varsayılanlar.",
  languageTitle: "Dil",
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
  appearanceTitle: "Görünüm ve hareket",
  appearanceDescription:
    "Yerel sunum tercihlerini önizle. Sistem erişilebilirlik ayarları üst sınır olmaya devam eder.",
  theme: "Tema",
  themeSystem: "Sistem",
  themeLight: "Açık",
  themeDark: "Koyu",
  material: "Materyal",
  materialClear: "Berrak",
  materialSoftGlass: "Yumuşak cam",
  materialReduced: "Azaltılmış saydamlık",
  motion: "Hareket",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  ambientEffects: "Ortam efektleri",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",
  density: "Yoğunluk",
  densityComfortable: "Rahat",
  densityCompact: "Kompakt",
  backgroundPreset: "Uygulama arka planı",
  backgroundNone: "Yok",
  backgroundMist: "Sis",
  backgroundDepth: "Derinlik",
  previewActive: "Önizleme etkin",
  previewSurface: "Görünüm önizlemesi",
  previewMessage: "Temsili bir mesaj yüzeyi",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Önizlemeyi iptal et",
  resetPreferences: "Tercihleri sıfırla",
  preferenceError: "Yerel tercihler kaydedilemedi.",
  previewControl: "Hub kontrolü",
  notSet: "Ayarlanmadı",
  privacyTitle: "Kimlik ve gizlilik",
  privacyDescription:
    "Hesap herkese açık anahtarı kimliktir; görünen adlar global olarak benzersiz değildir.",
  privacyRoot:
    "Kök tohum hesabı yönetir. Normal cihaz işlemleri cihaz anahtarlarını kullanır.",
  privacyRestore:
    "Tohumla geri yükleme kimliği korur; geçmişi veya yedeği garanti etmez.",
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
  desktopTitle: "Masaüstü davranışı",
  desktopDescription:
    "Ana pencereyi kapatmak Hub'ı sistem tepsisine gizler. Yalnızca tepsideki Çıkış tam olarak kapatır.",
  desktopUnavailable:
    "Okuma/yazma masaüstü yetkisi yansıtılmadığı için başlangıçta çalıştır gösterilmiyor.",
  devicesTitle: "Cihazlar ve yetki",
  devicesDescription:
    "Cihaz nesilleri ve kök yönetici kullanılabilirliği geçerli hesap projeksiyonundan gelir.",
  manageDevices: "Cihazları yönet",
  voiceTitle: "Ses",
  voiceDescription:
    "Space ses kanallarının kullandığı mikrofon ve hoparlör ile nasıl konuştuğun. Yalnızca bu cihazda saklanır.",
  aboutTitle: "Hakkında ve tanılama",
  aboutDescription:
    "Yalnızca yerel projeksiyon bilgileri. Bu değerler bir sürüm veya sağlık iddiası değildir.",
  schemaVersion: "Şema sürümü",
  supportedSchemaVersion: "Desteklenen şema sürümü",
  storeOpen: "Depo açık",
  contentDegraded: "İçerik deposu bozulmuş",
  coarseNetwork: "Yerel ağ hizmeti durumu",
  yes: "Evet",
  no: "Hayır",
  help: "İçerik paylaşımı hakkında",
  title: "İçerik paylaşımı",
  subtitle: "Yerel kaynak ilkesi",
  closeSettings: "Ayarları kapat",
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
