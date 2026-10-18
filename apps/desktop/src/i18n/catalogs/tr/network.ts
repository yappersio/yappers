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
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("tr", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("tr", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("tr", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("tr", code, "network.refusal"),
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
    "Aktarma sunucunu ve posta kutunu birlikte ayarlar. Kaybettiysen sunucuda yappers-server link komutunu çalıştır.",
  serverLinkLabel: "Sunucu bağlantısı",
  serverLinkPlaceholder: "Sunucunun verdiği bağlantıyı yapıştır",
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
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("tr", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("tr", serverLinkErrorCode(error), "network.serverLinkError"),
};
