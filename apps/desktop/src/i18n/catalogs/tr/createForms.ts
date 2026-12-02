// Turkish catalog mirror of ../en/createForms.ts (see that file's own doc).

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const createFormsMessages: MessageCatalog["createForms"] = {
  nameTooLong: "Bu ad çok uzun.",
  tryAgain: "Tekrar dene",
  skip: "Atla",

  admissionLegend: "Kimler katılabilir",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Davetle";
      case "approval":
        return "Onaylı";
      case "open":
        return "Herkese açık";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca davetli kişiler katılabilir.";
      case "approval":
        return "Katılma isteklerini üyeler onaylar.";
      case "open":
        return "Bağlantıya sahip herkes katılabilir.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Bu seçim kaydedilemedi. ${reason} Tekrar dene ya da Space ayarlarından değiştir.`,

  iconLabel: "Space simgesi",
  iconHint: "PNG ya da JPEG, en fazla 512 KB. Space'teki herkes görür.",
  iconChoose: "Görsel seç",
  iconChange: "Görseli değiştir",
  iconRemove: "Görseli kaldır",
  iconSaveFailed: (reason: string) =>
    `Simge kaydedilemedi. ${reason} Tekrar dene ya da Space ayarlarından ekle.`,

  defaultChannelsFailedTitle: "İlk kanallar eklenemedi",
  defaultChannelsFailed: (reason: string) =>
    `${reason} Kanalları kanal listesinden ekleyebilirsin.`,

  categoryLabel: "Kategori",
  categoryNone: "Kategorisiz",
  categoryNotSyncedNote: "Bu kanal, kategorinin izinlerini bir yönetici uygulayana kadar almaz.",
  channelNotSyncedToast: "Kanal oluşturuldu ama kategorinin izinlerini almadı; bir yönetici uygulayabilir.",
  categorySaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama kategoriye taşınamadı. ${reason} Listeden taşıyabilirsin.`,
  privateDescription:
    "Yalnızca seçtiğin üye ve roller okuyup yazar. Sahip ve yöneticiler hep girebilir.",

  channelSettingsTitle: "Kanal ayarları",
  channelSettingsHint: "İsteğe bağlı. Sonradan değiştirebilirsin.",
  optional: "İsteğe bağlı",
  topicSaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama konusu kaydedilemedi. ${reason} Kanal ayarlarından ayarlayabilirsin.`,
  slowModeSaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama yavaş modu kaydedilemedi. ${reason} Kanal ayarlarından ayarlayabilirsin.`,
  roomAppSetFailedTitle: "Oda oluşturuldu ama Yapp'i ayarlanamadı",
  roomAppSetFailedLine: "Odayı aç ve tekrar denemek için Uygulama seç'e bas.",
  roomAppInstallerOnly:
    "Burada Yapp'i yalnızca uygulama kurabilenler seçebilir. Odayı şimdi oluşturup Yapp'ini sonra ayarlayabilirsin.",
  roomAppPickFirst: "Bu odayı oluşturmak için bir Yapp seç.",

  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Metin kanalı";
      case "voice":
        return "Ses kanalı";
      case "announcement":
        return "Duyuru kanalı";
      case "app":
        return "Uygulama odası";
      case "forum":
        return "Forum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Mesajlar ve dosyalar";
      case "voice":
        return "Sesli konuş";
      case "announcement":
        return "Herkes okur, seçilenler yazar";
      case "app":
        return "Buradaki herkes için tek Yapp";
      case "forum":
        return "Üyelerin tartışabildiği gönderiler";
    }
  },
  writersLegend: "Kimler yazabilir",
  writersDescription:
    "Herkes okur. Sen, sahip ve yöneticiler hep yazabilir; aşağıdan ekle.",
  channelIconLabel: "Simge",
  channelIconNone: "Simge yok",
  channelIconChoose: "Simge seç",
  channelIconChange: "Simgeyi değiştir",
  channelIconRemove: "Simgeyi kaldır",
  channelIconMissing: "Bu simge artık yok. Başkasını seç ya da kaldır.",
  channelIconSaving: "Simge kaydediliyor…",
  channelIconSaveFailed: (reason: string) => `Simge kaydedilemedi. ${reason}`,

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Discord şablonundan içe aktar",
    title: "Discord'dan içe aktar",
    linkLabel: "Şablon bağlantısı",
    linkHint: "Bir discord.new ya da discord.com/template bağlantısı yapıştır. Yalnızca düzen gelir: kanallar, kategoriler ve roller.",
    linkInvalid: "Bu bir Discord şablon bağlantısı değil.",
    preview: "Önizle",
    back: "Geri",
    create: "Alanı oluştur",
    fetching: "Şablon Discord'dan alınıyor…",
    building: "Alanın kuruluyor…",
    nameLabel: "Alan adı",
    channelsHeading: "Kanallar",
    rolesHeading: "Roller",
    skippedHeading: "Gelmeyecekler",
    noRoles: "Herkes dışında rol yok.",
    uncategorized: "Kategorisiz",
    private: "Özel",
    readOnly: "Salt okunur",
    privacyTitle: "Discord'a bağlanılsın mı?",
    privacyBody: "Şablonu okumak için bu cihaz onu discord.com'dan ister, bu yüzden Discord IP adresini görür. Hesabınla ilgili hiçbir şey gönderilmez.",
    privacyContinue: "Devam et",
    privacyCancel: "Vazgeç",
    doneTitle: "Alanın hazır",
    doneMissing: "Birkaç parça oluşturulamadı. Bunları Alan ayarlarından ekleyebilirsin.",
    openSpace: "Alanı aç",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "@everyone üzerindeki Yönetici izni taşınmaz: her üyeye her izni verirdi.";
        case "unmapped_permissions":
          return "Yappers'ta karşılığı olan bir izin yok.";
        case "member_overwrites":
          return "Tek tek üyelere ait ayarlar Discord sunucusundaki kişileri gösterir.";
        case "channel_permissions":
          return "Yappers kanalları bu izin ayarlarını tutmuyor.";
        case "role_restriction":
          return "Bir rol, herkesin kullandığı bir kanalda gizlenemez ya da salt okunur tutulamaz.";
        case "slowmode":
          return "Kanal başına yavaş mod gelmez.";
        case "voice_user_limit":
          return "Buradaki ses kanallarında kişi sınırı yok.";
        case "age_restricted":
          return "Yaş sınırı gelmez.";
        case "stage_as_voice":
          return "Sahne kanalları ses kanalı olarak gelir.";
        case "unsupported_channel":
          return "Yappers'ta bu türde bir kanal yok.";
        case "afk_channel":
          return "Yappers'ta AFK kanalı yok.";
        case "verification_level":
          return "Doğrulama düzeyi gelmez. Kimlerin katılabileceğini Alan ayarlarından seç.";
        case "explicit_content_filter":
          return "İçerik filtresi gelmez. Alan ayarlarında bir kelime filtresi var.";
        case "role_icon":
          return "Rol simgeleri gelmez.";
        case "server_language":
          return "Sunucu dili gelmez.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Herkes izinleri";
        case "role":
          return "Rol";
        case "category":
          return "Kategori";
        case "category_permissions":
          return "Kategori izinleri";
        case "channel":
          return "Kanal";
        case "channel_topic":
          return "Kanal konusu";
        case "channel_placement":
          return "Kanalın kategorisi";
        case "channel_permissions":
          return "Kanal izinleri";
      }
    },
  },
};
