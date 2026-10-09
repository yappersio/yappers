// Turkish catalog mirror of ../en/mailbox.ts (see that file's own doc).

import type {
  MailboxEffectiveKind,
  MailboxFallbackReason,
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";
import type { MessageCatalog } from "../../types";

export const mailboxMessages: MessageCatalog["mailbox"] = {
  section: "Posta kutusu",
  title: "Posta kutusu",
  description:
    "Bu uygulama kapalıyken mesajların seni burada bekler. Arkadaşların ve Space üyeleri mesajlarını buraya bırakır, bu cihaz geri geldiğinde onları alır.",
  choicesLabel: "Posta kutunu seç",
  operator: "Operatörün posta kutusu",
  recommended: "Önerilen",
  operatorHint:
    "Varsayılan seçenek: Bu Yappers uygulamasını yayımlayanlar tarafından işletilir. Bu uygulama kapalıyken bile arkadaşların ve Space üyeleri sana ulaşır.",
  operatorUnavailable: "Yappers'ın bu sürümünde bir operatör posta kutusu yok.",
  thisDevice: "Yalnızca bu cihaz",
  thisDeviceHint:
    "Arkadaşların ve Space üyeleri sana yalnızca bu uygulama açıkken ulaşır.",
  custom: "Özel bir posta kutusu",
  customHint:
    "Başka birinin işlettiği bir posta kutusu. Operatörünün sana verdiği rotayı yapıştır.",
  routeLabel: "Posta kutusu rotası (JSON)",
  routeHint:
    "Posta kutusunun operatörünün paylaştığı rota dosyası: endpoint_id, direct_addresses ve relay_urls alanları.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Önce posta kutusu rotasını yapıştır.";
      case "too_large":
        return "Bu, bir posta kutusu rotası olamayacak kadar büyük.";
      case "not_json":
        return "Bu geçerli bir JSON değil. Rotayı sana geldiği gibi yapıştır.";
      case "shape":
        return "Bu bir posta kutusu rotası değil. 64 karakterlik küçük harfli bir endpoint_id ile direct_addresses ve relay_urls listeleri gerekiyor.";
    }
  },
  test: "Dene",
  testing: "Deneniyor...",
  answered: (time: string) => `Posta kutusu ${time} ms içinde yanıt verdi.`,
  testFailed: (error: MailboxTestError): string => {
    switch (error) {
      case "invalid_route":
        return "Yappers bu rotayı bu ağda kullanamıyor. Posta kutusunun operatörüyle kontrol et.";
      case "unreachable":
        return "Posta kutusu yanıt vermedi. Rotayı ve bu bilgisayarın çevrimiçi olup olmadığını kontrol et.";
      case "not_a_mailbox":
        return "Bu adreste bir şey yanıt verdi ama bu bir Yappers posta kutusu değil. Rotayı posta kutusunun operatörüyle kontrol et.";
      case "unavailable":
        return "Posta kutusu şu an denenemiyor. Birazdan yeniden dene.";
    }
  },
  checking: "Posta kutusunun yanıt verdiği denetleniyor...",
  apply: "Uygula",
  applied: "Posta kutusu ayarları uygulandı.",
  inUse: "Şu an kullanılan",
  notSetUp: "Henüz kurulmadı",
  effective: (kind: MailboxEffectiveKind, endpoint: string): string => {
    switch (kind) {
      case "operator":
        return `Operatörün posta kutusu (${endpoint})`;
      case "this_device":
        return `Bu cihaz (${endpoint})`;
      case "custom":
        return `Özel posta kutun (${endpoint})`;
      case "other":
        return `Başka bir posta kutusu (${endpoint})`;
    }
  },
  fallback: (reason: MailboxFallbackReason): string => {
    switch (reason) {
      case "operator_unavailable":
        return "Bu sürümde operatör posta kutusu olmadığı için bu cihazın kendi posta kutusu kullanılıyor.";
      case "rotation_in_grace":
        return "Posta kutun yakın zamanda değişti; seçimin, önceki kutu artık denetlenmeyene kadar bekliyor. Sonrasında yeniden uygula.";
      case "mailbox_not_adopted":
        return "Seçtiğin posta kutusu kurulamadı, bu yüzden önceki kullanılmaya devam ediyor. Rotasını kontrol edip yeniden uygula.";
      case "waits_for_network":
        return "Seçimin kaydedildi. Bu uygulamanın ağı bir sonraki başlayışında devreye girer.";
      case "changed_elsewhere":
        return "Sen seçtikten sonra hesabının başka bir cihazı hesabın posta kutusunu değiştirdi, bu yüzden o kullanılmaya devam ediyor. Geri dönmek için seçimini yeniden uygula.";
    }
  },
  graceEnds: (date: string) =>
    `Önceki posta kutun ${date} tarihine kadar denetlenmeye devam ediyor.`,
  loadError: "Posta kutusu ayarları yüklenemedi.",
  refusal: (code: string, graceEnds: string | null): string => {
    switch (code) {
      case "mailbox_rotation_in_grace":
        return graceEnds === null
          ? "Posta kutun yakın zamanda değişti. Önceki kutu artık denetlenmediğinde başka bir kutuya geçebilirsin; öncekine geri dönmek şimdi de mümkün."
          : `Posta kutun yakın zamanda değişti. ${graceEnds} sonrasında başka bir kutuya geçebilirsin; önceki posta kutuna geri dönmek şimdi de mümkün.`;
      case "mailbox_route_invalid":
        return "Bu rota, Yappers'ın ulaşabileceği bir posta kutusunu göstermiyor. Posta kutusunun operatörüyle kontrol et.";
      case "mailbox_unreachable":
        return "Posta kutusu yanıt vermedi, bu yüzden hiçbir şey değişmedi. Rotayı ve bu bilgisayarın çevrimiçi olup olmadığını kontrol edip yeniden uygula.";
      case "mailbox_not_a_mailbox":
        return "Bu adreste bir şey yanıt verdi ama bu bir Yappers posta kutusu değil, bu yüzden hiçbir şey değişmedi. Rotayı posta kutusunun operatörüyle kontrol et.";
      default:
        return "Posta kutusu ayarları uygulanamadı. Yeniden dene.";
    }
  },
};
