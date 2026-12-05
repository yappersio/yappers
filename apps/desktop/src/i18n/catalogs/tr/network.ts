import { commandErrorMessage, serverLinkErrorCode } from "../../commandErrors";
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
    "Doğrudan bağlanamayınca bağlantın aktarma sunucusundan geçer.",
  choicesLabel: "Aktarma sunucularını seç",
  defaultRelays: "Varsayılan sunucular",
  defaultRelaysHint: "Yappers aktarma sunucuları (Avrupa, ABD) ve güvendiğin Space sunucuları.",
  defaultRelaysHintPrivate: "Yappers aktarma sunucuları (Avrupa, ABD) ve güvendiğin Space sunucuları.",
  ownRelays: "Kendi sunucuların",
  ownRelaysHint: "Senin işlettiğin en fazla üç sunucu.",
  statusOff: "Ağ çalışmadığı için aktarma sunucuları kapalı.",
  statusLocalOnly: "Yerel ağda aktarma sunucusu kullanılmıyor.",
  statusDefault: "Varsayılan sunucular kullanılıyor.",
  statusConnecting: "Sunucuna bağlanılıyor…",
  statusFallbackConnecting: "Varsayılan sunuculara bağlanılıyor…",
  statusCustom: (host: string) => `Kendi sunucun kullanılıyor (${host}).`,
  statusSpace: (host: string) => `Bir Space sunucusu kullanılıyor (${host}).`,
  statusSpaceConnecting: "Space sunucusuna bağlanılıyor…",
  statusFallenBack:
    "Tercih ettiğin sunucular yanıt vermiyor; Yappers aktarma sunucuları kullanılıyor.",
  statusLastResort: "Sunucularımız yanıt vermiyor; Yappers herkese açık aktarma sunucularını kullanıyor.",
  toastLastResort: "Sunucularımız yanıt vermiyor; Yappers herkese açık aktarma sunucularını kullanıyor.",
  toastLastResortEnded: "Sunucularımız yeniden yanıt veriyor ve kullanılıyor.",
  offlineNotice: "İnternet yok. Mesajların bağlantı gelince gönderilecek.",
  reconnectingNotice: "Yeniden bağlanıyor…",
  backOnlineNotice: "Yeniden çevrimiçisin.",
  toastReconnected: "Yedek aktarma sunucusu üzerinden yeniden bağlanıldı.",
  statusApplying: "Uygulanıyor…",
  statusTesting: "Sunucuların deneniyor…",
  pkarrLabel: "Adres arama",
  relayUnreachable: (host: string) => `${host} yanıt vermedi; hiçbir şey kaydedilmedi.`,
  urlLabel: (position: number) => `${position}. sunucu`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Sunucu ekle",
  removeRelay: (position: number) => `${position}. sunucuyu kaldır`,
  test: "Dene",
  testing: "Deneniyor…",
  connected: (time: string) => `${time} ms içinde bağlandı`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("tr", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("tr", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("tr", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("tr", code, "network.refusal"),
  save: "Kaydet",
  saved: "Ağ ayarları kaydedildi.",
  dropCustomTitle: "Varsayılana dönülsün mü?",
  dropCustomDescription: "Kendi aktarma sunucuların bu cihazdan kaldırılır.",
  dropCustomConfirm: "Varsayılana dön",
  dropCustomMailboxDescription:
    "Kendi aktarma sunucuların bu cihazdan kaldırılır. Sunucunun posta kutusu hâlâ kullanılıyor.",
  dropCustomMailboxSwitch: "Yappers posta kutusuna geç",
  mailboxLabel: "Posta kutusu",
  mailboxChecking: "Denetleniyor…",
  mailboxAnswering: "Yanıt veriyor",
  mailboxNotAnswering: "Yanıt vermiyor",
  mailboxDownNote: "Sana gelen mesajlar sunucun dönene kadar orada bekler.",
  mailboxDefaultLabel: "Yappers posta kutusu",
  mailboxUseDefault: "Yappers'a geç",
  toastMailboxDefault: "Yappers posta kutusu kullanılıyor.",
  toastServerDefault: "Varsayılan sunucular ve Yappers posta kutusu kullanılıyor.",
  loadError: "Ağ ayarları yüklenemedi.",
  restartTitle: "Ağ yeniden başlatılsın mı?",
  restartDescription:
    "Süren aramalar ve dosya aktarımları kesilir.",
  restartInCallDescription:
    "Araman ve süren dosya aktarımları kesilir.",
  restartConfirm: "Uygula ve yeniden başlat",
  restartStale:
    "Bu arada ayarlar değişti; hiçbir şey uygulanmadı. Kontrol edip tekrar uygula.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Tercih edilen sunucular yanıt vermiyor. Başka bir aktarma sunucusu kullanılıyor."
      : `${host} yanıt vermiyor. Başka bir aktarma sunucusu kullanılıyor.`,
  toastRecovered: (host: string) =>
    `${host} yeniden yanıt veriyor ve kullanılıyor.`,
  serverTitle: "Sunucunu ekle",
  serverHint:
    "Aktarma sunucunu ve posta kutunu ayarlar; bağlantıyı yappers-relay verir.",
  serverGuide: "Kurulum rehberi",
  serverLinkLabel: "Sunucu bağlantısı",
  serverLinkPlaceholder: "Sunucu bağlantını yapıştır",
  serverUse: "Bu sunucuyu kullan",
  serverApplied: "Sunucun kullanılıyor.",
  serverConfirmTitle: "Bu sunucu kullanılsın mı?",
  serverConfirmDescription: "Hesabın onun posta kutusunu, bu cihaz da aktarma sunucusunu kullanır.",
  serverConfirmRelays: (hosts: string) => `Aktarma sunucusu: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Posta kutusu: ${hosts}`,
  serverRelayRefused: (host: string) =>
    `${host} yanıt vermedi; hiçbir şey değişmedi.`,
  serverRelayConnected: (host: string, time: string) =>
    `${host} aktarma sunucusu ${time} ms içinde bağlandı.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("tr", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("tr", serverLinkErrorCode(error), "network.serverLinkError"),
};
