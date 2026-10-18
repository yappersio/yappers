import { commandErrorMessage } from "../../commandErrors";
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
    "Yappers kapalıyken mesajların burada bekler. Arkadaşların ve Space üyeleri mesajları buraya bırakır; cihazın açılınca alır.",
  choicesLabel: "Posta kutunu seç",
  operator: "Yappers posta kutusu",
  recommended: "Önerilen",
  operatorHint:
    "Varsayılan. Yappers'ı yayımlayanlar işletir. Yappers kapalıyken de arkadaşların ve Space üyeleri sana ulaşır.",
  operatorUnavailable: "Bu Yappers sürümünde hazır posta kutusu yok.",
  thisDevice: "Yalnızca bu cihaz",
  thisDeviceHint:
    "Arkadaşların ve Space üyeleri sana yalnızca Yappers açıkken ulaşır.",
  custom: "Özel bir posta kutusu",
  customHint:
    "Başka birinin işlettiği posta kutusu. Sana verilen rotayı yapıştır.",
  routeLabel: "Posta kutusu rotası (JSON)",
  routeHint:
    "Posta kutusunu işletenin verdiği dosya: endpoint_id, direct_addresses ve relay_urls alanları.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Önce posta kutusu rotasını yapıştır.";
      case "too_large":
        return "Posta kutusu rotası için çok büyük.";
      case "not_json":
        return "Bu geçerli bir JSON değil. Rotayı sana geldiği gibi yapıştır.";
      case "shape":
        return "Bu bir posta kutusu rotası değil. 64 karakterlik küçük harfli bir endpoint_id ile direct_addresses ve relay_urls listeleri gerekiyor.";
    }
  },
  test: "Dene",
  testing: "Deneniyor…",
  answered: (time: string) => `Posta kutusu ${time} ms içinde yanıt verdi.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("tr", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Posta kutusu kontrol ediliyor…",
  apply: "Uygula",
  applied: "Posta kutusu ayarları uygulandı.",
  inUse: "Şu an kullanılan",
  notSetUp: "Henüz kurulmadı",
  effective: (kind: MailboxEffectiveKind, endpoint: string): string => {
    switch (kind) {
      case "operator":
        return `Yappers posta kutusu (${endpoint})`;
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
        return "Bu sürümde hazır posta kutusu yok; bu cihazın kendi posta kutusu kullanılıyor.";
      case "rotation_in_grace":
        return "Posta kutun kısa süre önce değişti; seçimin, eskisi bırakılana kadar bekliyor. Sonra tekrar uygula.";
      case "mailbox_not_adopted":
        return "Seçtiğin posta kutusu kurulamadı; önceki kullanılıyor. Rotayı kontrol edip tekrar uygula.";
      case "waits_for_network":
        return "Seçimin kaydedildi. Ağ bir sonraki başlayışta kullanır.";
      case "changed_elsewhere":
        return "Sen seçtikten sonra başka bir cihazın posta kutusunu değiştirdi; o kullanılıyor. Kendi seçimine dönmek için tekrar uygula.";
    }
  },
  graceEnds: (date: string) =>
    `Önceki posta kutun ${date} tarihine kadar kontrol edilmeye devam ediyor.`,
  loadError: "Posta kutusu ayarları yüklenemedi.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("tr", code, "mailbox.refusal", graceEnds),
};
