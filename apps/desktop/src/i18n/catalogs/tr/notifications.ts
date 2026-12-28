import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";
import type { MessageCatalog } from "../../types";

export const notificationsMessages: MessageCatalog["notifications"] = {
  section: "Bildirimler",
  title: "Bildirimler",
  pushLabel: "Uyandırma bildirimi",
  pushHint: "Yappers kapalıyken yeni mesajları alır. Mesaj içeriği gönderilmez.",
  pushPrivacy: "Gizli modda varsayılan olarak kapalı.",
  pushUnsupported: "Uyandırma bildirimi kullanılamıyor.",
  pushEnabled: "Uyandırma bildirimi açıldı.",
  pushDisabled: "Uyandırma bildirimi kapatıldı.",
  pushFailed: "Uyandırma bildirimi güncellenemedi. Tekrar dene.",
  pushPending: "Uyandırma bildirimi güncelleniyor…",

  mobileSystemTitle: "Sistem bildirimleri",
  mobileEnable: "Sistem bildirimlerini göster",
  mobileChannelName: "Mesajlar ve arkadaşlık istekleri",
  mobileHiddenBody: "Yappers'ta yeni bir şey var.",
  mobileSilentChannelName: "Sessiz mesajlar ve arkadaşlık istekleri",
  mobilePermissionLoading: "Bildirim izni kontrol ediliyor…",
  mobilePermissionAllowed: "Bildirimlere izin verildi.",
  mobilePermissionBlocked: "Bildirimler kapalı. Buradan ya da Android ayarlarından izin verebilirsin.",
  mobileChannelBlocked: "Android ayarlarında bazı bildirim türleri kapalı.",
  mobilePermissionFailed: "Bildirim ayarları okunamadı. Android ayarlarına bak.",
  mobilePermissionRequest: "Bildirimlere izin ver",
  mobileOpenSystemSettings: "Android ayarlarını aç",
  mobileFullScreenCalls: "Aramaların kilit ekranında görünmesini sağlar",
  mobileFullScreenAction: "Ayarları aç",

  mobileCallChannelName: "Gelen aramalar",
  mobileTransferChannel: "Dosya aktarımları",
  mobileTransferTitle: "Dosyalar aktarılıyor",
  mobileTransferBody: (count: string): string =>
    count === "1" ? "1 aktarım sürüyor" : `${count} aktarım sürüyor`,
  backgroundConnection: "Arka planda bağlı kal",
  backgroundConnectionDescription: "Yappers arka plandayken mesajlar daha hızlı gelir. Sürekli bir bildirim gösterir ve daha fazla pil kullanır.",
  batteryOptimized: "Android, pil tasarrufu için Yappers'ı arka planda durdurabilir.",
  batteryOptimizedAction: "İzin ver",

  iosOpenSystemSettings: "iOS ayarlarını aç",
  iosPermissionBlocked: "Bildirimler kapalı. Buradan ya da iOS ayarlarından izin verebilirsin.",
  iosPermissionFailed: "Bildirim ayarları okunamadı. iOS ayarlarına bak.",
  iosSoundLimited: "Bildirim sesleri iOS ayarlarında kapalı.",
  iosDeliveryScope: "iOS'e ve uyandırma bildirimine bağlı.",
  iosSoundScope: "Bildirim sesleri iOS ayarlarına uyar.",
  mobileSystemUnavailable: "Sistem bildirimleri henüz kullanılamıyor. Aşağıdaki sesler Yappers açıkken çalar.",
  mobileDoNotDisturbDescription: "Bu cihazda bildirimleri susturur. Arayüz sesleri ve titreşim açık kalır.",
  haptics: "Titreşim",

  description:
    "Bu cihazdaki bildirimler, sesler ve Rahatsız etme.",
  desktop: "Masaüstü bildirimleri",

  showContent: "Mesaj içeriğini göster",
  showContentDescription:
    "Kapalıysa bildirim yalnızca yeni mesaj olduğunu söyler.",
  soundsGroup: "Sesler",
  sounds: "Bildirim seslerini çal",

  volume: "Ses düzeyi",
  volumePercent: (percent: number): string => `%${percent}`,
  testSound: "Sesi dene",
  uiSoundsGroup: "Arayüz sesleri",
  uiSounds: "Arayüz seslerini çal",

  uiVolume: "Arayüz ses düzeyi",
  clickSounds: "Düğmelerde tıklama sesi çal",

  doNotDisturb: "Rahatsız etme",
  doNotDisturbDescription:
    "Bu cihazda tüm bildirimleri susturur. Arayüz sesleri ve okunmamış sayıları kalır.",

  spaceNotifications: "Bildirimler",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "Tüm mesajlar";
      case "mentions":
        return "Yalnızca bahsetmeler";
      case "nothing":
        return "Hiçbiri";
    }
  },
  muteChannel: "Kanalı sessize al",
  mute: {
    mute: "Sessize al",
    unmute: "Sesi aç",
    muteChannel: "Kanalı sessize al",
    unmuteChannel: "Kanalın sesini aç",
    muteChat: "Sohbeti sessize al",
    unmuteChat: "Sohbetin sesini aç",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 dakika";
        case "1h":
          return "1 saat";
        case "8h":
          return "8 saat";
        case "24h":
          return "24 saat";
        case "forever":
          return "Ben açana kadar";
      }
    },
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string =>
      remaining === null
        ? "Sessiz \u{b7} ben açana kadar"
        : `Sessiz \u{b7} ${remaining.amount} ${remaining.unit === "minutes" ? "dk" : "sa"} kaldı`,
  },
  conversationGone: "Bu sohbet artık yok.",
  muteLimitReached: "Çok fazla Space ya da kanal sessize alındı. Başkasını sessize almak için birinin sesini aç.",
  toast: {
    newMessage: "Yeni mesaj",
    newMention: "Yeni bahsetme",
    inviteLink: "Davet bağlantısı",
    friendCode: "Arkadaş kodu",
    code: "Kod",
    newMessages: (count: string): string => `${count} yeni mesaj`,
    summaryBody: (count: string, text: string): string => `${count} yeni mesaj \u{00b7} ${text}`,
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} senden bahsetti: ${text}`,
    unknownActor: "Bilinmeyen kişi",
    friendRequestTitle: "Yeni arkadaşlık isteği",
    friendRequestBody: (name: string): string => `${name} seninle arkadaş olmak istiyor.`,
    friendRequestsTitle: "Yeni arkadaşlık istekleri",
    friendRequestsBody: (count: string): string => `${count} kişi seninle arkadaş olmak istiyor.`,
    friendAcceptedTitle: "Arkadaşlık isteği kabul edildi",
    friendAcceptedBody: (name: string): string => `${name} arkadaşlık isteğini kabul etti.`,
    lockedTitle: "Yappers",
    lockedBody: "Yeni bir şey var. Görmek için Yappers'ın kilidini aç.",
    untitledGroup: "Grup sohbeti",
  },
};
