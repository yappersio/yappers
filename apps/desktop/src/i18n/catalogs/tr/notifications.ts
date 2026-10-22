import type { NotificationLevel } from "../../../app/notifications/notificationLevels";
import type { MessageCatalog } from "../../types";

export const notificationsMessages: MessageCatalog["notifications"] = {
  section: "Bildirimler",
  title: "Bildirimler",
  pushLabel: "Uyandırma bildirimi",
  pushHint: "Yappers kapalıyken telefonun yeni mesajları kontrol etmesini sağlar. Bildirim mesaj içeriği taşımaz. Diğer cihazların, bahsetmeler ve yanıtlar için bu cihazı uyandırabilir.",
  pushPrivacy: "Gizlilik modunda varsayılan olarak kapalı.",
  pushUnsupported: "Uyandırma bildirimi kullanılamıyor.",
  pushEnabled: "Uyandırma bildirimi açıldı.",
  pushDisabled: "Uyandırma bildirimi kapatıldı.",
  pushFailed: "Uyandırma bildirimi güncellenemedi. Tekrar dene.",
  pushPending: "Uyandırma bildirimi güncelleniyor…",
  mobileDescription: "Bu cihazdaki bildirimler ve sesler.",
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
  mobileOpenSystemSettings: "Android bildirim ayarlarını aç",
  mobileDeliveryScope: "Arka planda iletim, Android'e ve uyandırma bildirimi ayarına bağlıdır. Zorla durdurduktan sonra Yappers'ı yeniden aç.",
  mobileCallChannelName: "Gelen aramalar",
  backgroundConnection: "Arka planda bağlı kal",
  backgroundConnectionDescription: "Yappers kapalıyken de mesajlar ve aramalar gelir. Daha fazla pil kullanır.",
  batteryOptimized: "Android, pil tasarrufu için Yappers'ı arka planda durdurabilir.",
  batteryOptimizedAction: "İzin ver",
  mobileSoundScope: "Bildirimler Android'in sesini ve ses düzeyini kullanır. Aşağıdaki ses Yappers içindir; sıfıra indirirsen bildirimler de sessiz olur.",
  iosOpenSystemSettings: "iOS bildirim ayarlarını aç",
  iosPermissionBlocked: "Bildirimler kapalı. Buradan ya da iOS ayarlarından izin verebilirsin.",
  iosPermissionFailed: "Bildirim ayarları okunamadı. iOS ayarlarına bak.",
  iosSoundLimited: "Bildirim sesleri iOS ayarlarında kapalı.",
  iosDeliveryScope: "Arka planda iletim, iOS'e ve uyandırma bildirimi ayarına bağlıdır.",
  iosSoundScope: "Bildirim sesleri iOS ayarlarına uyar. Aşağıdaki ses Yappers içindir.",
  mobileSystemUnavailable: "Telefonda bildirimler henüz yok. Aşağıdaki sesler Yappers açıkken çalar.",
  mobileDoNotDisturbDescription: "Bu cihazda bildirimleri ve seslerini kapatır. Arayüz sesleri ve titreşim açık kalır.",
  hapticsGroup: "Titreşim",
  haptics: "Titreşim",
  hapticsDescription: "Uzun basınca, mesaj gönderince ve seçim yapınca hafif titreşim. Cihazının titreşim ayarına uyar.",
  description:
    "Bu cihazdaki bildirimler, sesler ve Rahatsız etme.",
  desktopGroup: "Masaüstü bildirimleri",
  desktop: "Masaüstü bildirimlerini göster",
  desktopDescription:
    "Yappers arka plandayken ya da sohbet açık değilken yeni mesaj, bahsetme ve arkadaşlık isteklerini bildirir.",
  showContent: "Mesaj içeriğini göster",
  showContentDescription:
    "Kapalıysa bildirim yalnızca yeni mesaj olduğunu söyler, içeriğini göstermez.",
  soundsGroup: "Sesler",
  sounds: "Bildirim seslerini çal",
  soundsDescription:
    "Mesaj, bahsetme, özel mesaj, arkadaşlık isteği ve ses kanalına giriş çıkışlarda temana uygun kısa bir ses.",
  volume: "Ses düzeyi",
  volumePercent: (percent: number): string => `%${percent}`,
  testSound: "Sesi dene",
  uiSoundsGroup: "Arayüz sesleri",
  uiSounds: "Arayüz seslerini çal",
  uiSoundsDescription:
    "Yaptıkların için kısa sesler: aramaya girip çıkma, mikrofonu kapatma, tepki, oluşturma ve silme, ayar kaydetme, Space'ler arasında geçiş. Rahatsız etme bunları kapatmaz.",
  uiVolume: "Arayüz ses düzeyi",
  clickSounds: "Düğmelerde tıklama sesi çal",
  clickSoundsDescription:
    "Düğmeye basınca yumuşak bir tık. Arayüz sesleri açık olmalı.",
  doNotDisturb: "Rahatsız etme",
  doNotDisturbDescription:
    "Bu cihazda tüm bildirimleri ve seslerini kapatır. Arayüz sesleri açık kalır. Okunmamış sayıları ve rozet yine güncellenir.",
  mutesNote:
    "Bir Space'in bildirimlerini Space listesindeki menüsünden, bir kanalınkini başlıktaki zil düğmesinden ayarla. Sessize alınanlar bildirim ve ses çıkarmaz, rozete sayılmaz.",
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
  conversationGone: "Bu sohbet artık yok.",
  toast: {
    newMessage: "Yeni mesaj",
    newMention: "Yeni bahsetme",
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} senden bahsetti: ${text}`,
    friendRequestTitle: "Yeni arkadaşlık isteği",
    friendRequestBody: (name: string): string => `${name} seninle arkadaş olmak istiyor.`,
    friendAcceptedTitle: "Arkadaşlık isteği kabul edildi",
    friendAcceptedBody: (name: string): string => `${name} arkadaşlık isteğini kabul etti.`,
    lockedTitle: "Yappers",
    lockedBody: "Yeni bir şey var. Görmek için Yappers'ın kilidini aç.",
  },
};
