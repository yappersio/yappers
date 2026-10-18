import type { NotificationLevel } from "../../../app/notifications/notificationLevels";
import type { MessageCatalog } from "../../types";

export const notificationsMessages: MessageCatalog["notifications"] = {
  section: "Bildirimler",
  title: "Bildirimler",
  mobileDescription: "Bu cihazdaki sistem bildirimleri ve ses tercihleri.",
  mobileSystemTitle: "Sistem bildirimleri",
  mobileEnable: "Sistem bildirimlerini göster",
  mobileChannelName: "Mesajlar ve arkadaşlık istekleri",
  mobileHiddenBody: "Yappers'da yeni etkinliğiniz var.",
  mobileSilentChannelName: "Sessiz mesajlar ve arkadaşlık istekleri",
  mobilePermissionLoading: "Sistem bildirim izni kontrol ediliyor…",
  mobilePermissionAllowed: "Sistem bildirimlerine izin veriliyor.",
  mobilePermissionBlocked: "Sistem bildirimleri engellenmiş. Buradan veya Android ayarlarından izin verebilirsiniz.",
  mobileChannelBlocked: "Android ayarlarında bir veya daha fazla bildirim kanalı engellenmiş.",
  mobilePermissionFailed: "Sistem bildirim ayarları okunamadı. Android ayarlarını deneyin.",
  mobilePermissionRequest: "Bildirimlere izin ver",
  mobileOpenSystemSettings: "Android bildirim ayarlarını aç",
  mobileDeliveryScope: "Bildirimler push servisi olmadan doğrudan Yappers'tan gelir. Zorla durdurursan Yappers'ı yeniden açana kadar bekler.",
  mobileCallChannelName: "Gelen aramalar",
  backgroundConnection: "Arka planda bağlı kal",
  backgroundConnectionDescription: "Yappers kapalıyken de mesajlar ve aramalar gelir. Daha fazla pil kullanır.",
  batteryOptimized: "Android, pil tasarrufu için Yappers'ı arka planda durdurabilir.",
  batteryOptimizedAction: "İzin ver",
  mobileSoundScope: "Sistem bildirimleri Android'in sesini ve ses düzeyini kullanır. Aşağıdaki uygulama ses önizlemesi ayrıdır; ses düzeyini sıfıra indirmek sistem bildirimlerini de sessize alır.",
  iosOpenSystemSettings: "iOS bildirim ayarlarını aç",
  iosPermissionBlocked: "Sistem bildirimleri engellenmiş. Buradan veya iOS ayarlarından izin verebilirsiniz.",
  iosPermissionFailed: "Bildirim ayarları okunamadı. iOS ayarlarını deneyin.",
  iosSoundLimited: "Bildirim sesleri iOS ayarlarında kapalı.",
  iosDeliveryScope: "Yappers çalışırken bildirim gösterir. iOS bunları durdurabilir; push kullanılamaz.",
  iosSoundScope: "Sistem bildirim sesleri iOS ayarlarını kullanır. Uygulama ses önizlemesi ayrıdır.",
  mobileSystemUnavailable: "Sistem bildirimleri mobil uygulamada henüz kullanılamıyor. Aşağıdaki ses tercihleri Yappers açıkken geçerlidir.",
  mobileDoNotDisturbDescription: "Bu cihazdaki bildirimleri ve bildirim seslerini susturur. Arayüz sesleri ve dokunma geri bildirimi açık kalır.",
  hapticsGroup: "Dokunma geri bildirimi",
  haptics: "Titreşim geri bildirimi",
  hapticsDescription: "Uzun basma, mesaj gönderme ve kontrol seçimlerinde hafif geri bildirim. Varsayılan olarak açık; cihazının sistem ayarını dikkate alır.",
  description:
    "Yappers'ın bu cihazda seni nasıl bilgilendireceği: sistem bildirimleri, sesler ve Rahatsız Etme. Yalnızca bu cihazda saklanır.",
  desktopGroup: "Masaüstü bildirimleri",
  desktop: "Masaüstü bildirimlerini göster",
  desktopDescription:
    "Yappers arka plandayken veya konuşma açık değilken yeni mesajlar, bahsetmeler ve arkadaşlık istekleri için sistem bildirimi gösterir.",
  showContent: "Mesaj içeriğini göster",
  showContentDescription:
    "Kapalıyken bildirim yalnızca yeni bir mesaj olduğunu söyler, mesajın ne dediğini göstermez.",
  soundsGroup: "Sesler",
  sounds: "Bildirim seslerini çal",
  soundsDescription:
    "Mesajlar, bahsetmeler, doğrudan mesajlar, arkadaşlık istekleri ve ses kanalına girip çıkanlar için geçerli görünümünün tarzında kısa bir ses.",
  volume: "Ses düzeyi",
  volumePercent: (percent: number): string => `%${percent}`,
  testSound: "Deneme sesi çal",
  uiSoundsGroup: "Arayüz sesleri",
  uiSounds: "Arayüz seslerini çal",
  uiSoundsDescription:
    "Yaptıkların için kısa sesler: bir çağrıya girip çıkma, sesi kapatma, tepki verme, oluşturma ve silme, bir ayarı kaydetme ve Space'ler arasında gezinme. Rahatsız Etme bunları kapatmaz.",
  uiVolume: "Arayüz ses düzeyi",
  clickSounds: "Düğmelerde tıklama sesi çal",
  clickSoundsDescription:
    "Bir düğmeye bastığında yumuşak bir tık sesi. Arayüz seslerinin açık olması gerekir.",
  doNotDisturb: "Rahatsız Etme",
  doNotDisturbDescription:
    "Bu cihazdaki tüm bildirimleri ve bildirim seslerini kapatır. Arayüz sesleri açık kalır. Okunmamış sayıları ve uygulama simgesindeki rozet yine de güncellenir.",
  mutesNote:
    "Bir Space'in seni neyle bildireceğini Space'ler listesindeki menüsünden seçebilir, bir kanalı başlığındaki zil düğmesiyle sessize alabilirsin. Hiçbiri seçili Space veya sessize alınan kanal bildirim ya da ses çıkarmaz ve rozete sayı eklemez.",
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
  conversationGone: "Bu konuşma artık kullanılamıyor.",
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
    lockedBody: "Yeni etkinliğin var. Görmek için Yappers'ın kilidini aç.",
  },
};
