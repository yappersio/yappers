import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/mailbox.ts (see that file's own doc).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";
import type { MessageCatalog } from "../../types";

export const mailboxMessages: MessageCatalog["mailbox"] = {
  setupStatus: "Kurulum",
  setUp: "Kuruldu",
  deliveryHealth: "Çevrimdışı teslimat",
  health: {
    unknown: "Henüz kontrol edilmedi",
    healthy: "Kullanılabilir",
    degraded: "Teslimat daha uzun sürebilir",
    unavailable: "Şu anda kullanılamıyor",
  },
  section: "Posta kutusu",
  title: "Posta kutusu",
  description:
    "Yappers kapalıyken mesajların burada bekler.",
  choicesLabel: "Posta kutunu seç",
  operator: "Yappers posta kutusu",
  recommended: "Önerilen",
  operatorHint:
    "Bu sürüm için yapılandırılmış posta kutularını kullan.",
  operatorUnavailable: "Bu uygulamada Yappers posta kutusu henüz kurulmadı.",
  custom: "Özel bir posta kutusu",
  customHint:
    "Başka birinin posta kutusu. Verdiği rotayı yapıştır.",
  routeLabel: "Posta kutusu rotası (JSON)",
  routeHint:
    "Posta kutusu sahibinin verdiği rota dosyası.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Önce posta kutusu rotasını yapıştır.";
      case "too_large":
        return "Posta kutusu rotası için çok büyük.";
      case "not_json":
        return "Bu geçerli bir JSON değil. Rotayı sana geldiği gibi yapıştır.";
      case "shape":
        return "Bu bir posta kutusu rotası değil. Sana verilen dosyayı olduğu gibi yapıştır.";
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
  setupPending: "Posta kutusu kurulumu tamamlanmadı. Yeniden denemek için uygulamayı çevrimiçi tutun.",
  configurationUnavailable: "Yapılandırılmış bazı posta kutuları kullanılamıyor.",
  loadError: "Posta kutusu ayarları yüklenemedi.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("tr", code, "mailbox.refusal", graceEnds),
};
