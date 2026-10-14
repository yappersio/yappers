// Turkish catalog mirror of ../en/network.ts (see that file's own doc).

import type { RelayTestError } from "../../../bridge/relaySettingsBridge";
import type {
  RelayListError,
  RelayUrlError,
} from "../../../features/settings/relaySettingsModel";
import type { ServerLinkError } from "../../../features/settings/serverLinkModel";
import type { MessageCatalog } from "../../types";

export const networkMessages: MessageCatalog["network"] = {
  title: "Aktarma sunucuları",
  description:
    "Cihazların başkalarına doğrudan bağlanamadığında bağlantıların aktarma sunucuları üzerinden geçer.",
  explanation:
    "Başkaları hangi aktarma sunucusunu kullanırsa kullansın sana ulaşmaya devam eder. Sunucun yanıt vermezse Yappers kendiliğinden varsayılan sunuculara geçer, sunucun yeniden yanıt verince de ona döner.",
  choicesLabel: "Aktarma sunucularını seç",
  defaultRelays: "Varsayılan aktarma sunucuları",
  defaultRelaysHint: (host: string) =>
    `Yappers'ın kendi sunucusu (${host}). Kurman gereken bir şey yok.`,
  ownRelays: "Kendi aktarma sunucuların",
  ownRelaysHint: "Kendi işlettiğin en fazla üç sunucu.",
  statusOff: "Ağ çalışmadığı için aktarma sunucuları kapalı.",
  statusLocalOnly: "Yerel ağda aktarma sunucusu kullanılmıyor.",
  statusDefault: "Varsayılan aktarma sunucuları kullanılıyor.",
  statusConnecting: "Sunucuna bağlanılıyor...",
  statusFallbackConnecting: "Varsayılan aktarma sunucularına bağlanılıyor...",
  statusCustom: (host: string) => `Kendi sunucun kullanılıyor (${host}).`,
  statusFallenBack:
    "Sunucun yanıt vermiyor, bu yüzden Yappers şimdilik varsayılan sunucuları kullanıyor.",
  statusApplying: "Uygulanıyor...",
  urlLabel: (position: number) => `${position}. sunucu`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Sunucu ekle",
  removeRelay: (position: number) => `${position}. sunucuyu kaldır`,
  test: "Dene",
  testing: "Deneniyor...",
  connected: (time: string) => `${time} ms içinde bağlandı`,
  testFailed: (error: RelayTestError): string => {
    switch (error) {
      case "invalid_url":
        return "Bu, Yappers'ın kullanabileceği bir sunucu adresi değil.";
      case "unreachable":
        return "Sunucu yanıt vermedi.";
      case "unavailable":
        return "Sunucu şu an denenemiyor. Birazdan yeniden dene.";
    }
  },
  urlError: (error: RelayUrlError): string => {
    switch (error) {
      case "invalid":
        return "https://relay.example.org gibi, sunucu adı ve bağlantı noktasından sonra başka bir şey içermeyen bir adres gir.";
      case "scheme":
        return "https:// ile başlayan bir adres kullan. http:// yalnızca bu bilgisayardaki bir sunucu için geçerli.";
      case "too_long":
        return "Bu adres fazla uzun.";
      case "duplicate":
        return "Bu sunucu listede zaten var.";
    }
  },
  listError: (error: RelayListError): string => {
    switch (error) {
      case "empty":
        return "En az bir sunucu ekle.";
      case "too_many":
        return "Yappers en fazla üç sunucu kabul ediyor.";
    }
  },
  refusal: (code: string): string => {
    switch (code) {
      case "relay_settings_unavailable":
        return "Ağ ayarları şu an değiştirilemiyor. Birazdan yeniden dene.";
      default:
        return "Ağ ayarları kaydedilemedi. Yeniden dene.";
    }
  },
  save: "Kaydet",
  saved: "Ağ ayarları kaydedildi.",
  dropCustomTitle: "Varsayılan sunucular kullanılsın mı?",
  dropCustomDescription: "Kendi aktarma sunucuların bu cihazdan kaldırılır.",
  dropCustomConfirm: "Varsayılanları kullan",
  loadError: "Ağ ayarları yüklenemedi.",
  restartTitle: "Ağ bağlantısı yeniden başlatılsın mı?",
  restartDescription:
    "Bunu uygulamak Yappers'ın bağlantısını bir an için yeniden başlatır. Süren sesli aramalar ve dosya aktarımları yarıda kesilir.",
  restartInCallDescription:
    "Şu an bir aramadasın; bunu uygulamak aramanın bağlantısını keser. Süren dosya aktarımları da yarıda kesilir.",
  restartConfirm: "Uygula ve yeniden başlat",
  restartStale:
    "Sen karar verirken ayarlar değişti, bu yüzden hiçbir şey uygulanmadı. Ayarları kontrol edip yeniden uygula.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Aktarma sunucuların yanıt vermiyor. Yappers varsayılan sunuculara geçti."
      : `${host} sunucun yanıt vermiyor. Yappers varsayılan sunuculara geçti.`,
  toastRecovered: (host: string) =>
    `${host} sunucun yeniden yanıt veriyor. Yappers artık onu kullanıyor.`,
  serverTitle: "Sunucunu ekle",
  serverHint:
    "Sunucundaki kurulumun verdiği bağlantıyı yapıştır. Aktarma sunucunu ve posta kutunu birlikte ayarlar.",
  serverLinkLabel: "Sunucu bağlantısı",
  serverLinkPlaceholder: "yappers-server:...",
  serverUse: "Bu sunucuyu kullan",
  serverApplied: "Sunucun kullanılıyor.",
  serverConfirmTitle: "Bu sunucu kullanılsın mı?",
  serverConfirmDescription: "Bu cihaz bundan sonra onun aktarma sunucusunu ve posta kutusunu kullanır.",
  serverConfirmRelays: (hosts: string) => `Aktarma sunucusu: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Posta kutusu: ${hosts}`,
  serverRelayRefused: (host: string) =>
    `${host} aktarma sunucusu yanıt vermedi, bu yüzden hiçbir şey değişmedi.`,
  serverRelayConnected: (host: string, time: string) =>
    `${host} aktarma sunucusu ${time} ms içinde bağlandı.`,
  serverRelayFailed: (host: string, error: RelayTestError): string => {
    switch (error) {
      case "invalid_url":
        return `${host}, Yappers'ın kullanabileceği bir sunucu adresi değil.`;
      case "unreachable":
        return `${host} aktarma sunucusu yanıt vermedi.`;
      case "unavailable":
        return `${host} aktarma sunucusu şu an denenemiyor.`;
    }
  },
  serverLinkError: (error: ServerLinkError): string => {
    switch (error) {
      case "empty":
        return "Bir sunucu bağlantısı yapıştır.";
      case "too_long":
        return "Bu, bir sunucu bağlantısı olamayacak kadar uzun.";
      case "malformed":
        return "Bu bir sunucu bağlantısı değil. yappers-server: ile başlayan satırın tamamını kopyala.";
      case "version":
        return "Bu bağlantı Yappers'ın daha yeni bir sürümü için. Yappers'ı güncelleyip yeniden dene.";
      case "relays":
        return "Bağlantıdaki aktarma sunucusu adresleri kullanılamıyor.";
      case "mailbox":
        return "Bağlantıdaki posta kutusu kullanılamıyor.";
      case "pkarr":
        return "Bağlantıdaki adres arama sunucusu kullanılamıyor.";
      case "unavailable":
        return "Bağlantı şu an okunamıyor. Birazdan yeniden dene.";
    }
  },
};
