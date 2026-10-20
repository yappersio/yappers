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
    "Cihazın doğrudan bağlanamayınca bağlantın aktarma sunucusundan geçer.",
  explanation:
    "Önce kendi sunucuların, sonra Space ve Yappers sunucuları kullanılır. Başkaları hangi sunucuyu kullanırsa kullansın sana ulaşır.",
  choicesLabel: "Aktarma sunucularını seç",
  defaultRelays: "Varsayılan aktarma sunucuları",
  defaultRelaysHint: "Önce Space, ardından Yappers sunucuları (Avrupa, ABD).",
  ownRelays: "Kendi aktarma sunucuların",
  ownRelaysHint: "Senin işlettiğin en fazla üç sunucu.",
  statusOff: "Ağ çalışmadığı için aktarma sunucuları kapalı.",
  statusLocalOnly: "Yerel ağda aktarma sunucusu kullanılmıyor.",
  statusDefault: "Varsayılan aktarma sunucuları kullanılıyor.",
  statusConnecting: "Sunucuna bağlanılıyor…",
  statusFallbackConnecting: "Varsayılan sunuculara bağlanılıyor…",
  statusCustom: (host: string) => `Kendi sunucun kullanılıyor (${host}).`,
  statusSpace: (host: string) => `Bir Space sunucusu kullanılıyor (${host}).`,
  statusSpaceConnecting: "Space sunucusuna bağlanılıyor…",
  statusFallenBack:
    "Tercih edilen sunucular yanıt vermiyor; uygulamanın sunucuları kullanılıyor.",
  statusLastResort: "Sunucularımız yanıt vermiyor; Yappers genel sunucuları kullanıyor.",
  toastLastResort: "Sunucularımız yanıt vermiyor; Yappers genel sunucuları kullanıyor.",
  toastLastResortEnded: "Sunucularımız yeniden yanıt veriyor ve kullanılıyor.",
  toastReconnected: "Yedek relay üzerinden yeniden bağlanıldı.",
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
  dropCustomTitle: "Varsayılan sunucular kullanılsın mı?",
  dropCustomDescription: "Kendi aktarma sunucuların bu cihazdan kaldırılır.",
  dropCustomConfirm: "Varsayılanları kullan",
  dropCustomMailboxDescription:
    "Kendi aktarma sunucuların bu cihazdan kaldırılır. Sunucunun posta kutusu hâlâ kullanılıyor.",
  dropCustomMailboxSwitch: "Yappers posta kutusunu da kullan",
  mailboxLabel: "Posta kutusu",
  mailboxChecking: "Denetleniyor…",
  mailboxAnswering: "Yanıt veriyor",
  mailboxNotAnswering: "Yanıt vermiyor",
  mailboxDownNote: "Sana gelen mesajlar sunucun dönene kadar orada bekler.",
  mailboxUseDefault: "Yappers posta kutusunu kullan",
  toastMailboxDefault: "Yappers posta kutusu kullanılıyor.",
  toastServerDefault: "Varsayılan sunucular ve Yappers posta kutusu kullanılıyor.",
  loadError: "Ağ ayarları yüklenemedi.",
  restartTitle: "Ağ bağlantısı yeniden başlatılsın mı?",
  restartDescription:
    "Yappers'ın bağlantısı bir an kesilip yeniden kurulur. Süren aramalar ve dosya aktarımları kesilir.",
  restartInCallDescription:
    "Şu an aramadasın; uygularsan araman kesilir. Süren dosya aktarımları da kesilir.",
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
    "Aktarma sunucunu ve posta kutunu birlikte ayarlar. Bağlantıyı kaybettiysen sunucuda yappers-server link komutunu çalıştır.",
  serverLinkLabel: "Sunucu bağlantısı",
  serverLinkPlaceholder: "Sunucunun verdiği bağlantıyı yapıştır",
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
