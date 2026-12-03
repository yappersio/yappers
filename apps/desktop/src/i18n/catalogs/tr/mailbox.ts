import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/mailbox.ts (see that file's own doc).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";
import type { MessageCatalog } from "../../types";

export const mailboxMessages: MessageCatalog["mailbox"] = {
  setupStatus: "Kurulum",
  setUp: "Kur",
  deliveryHealth: "Çevrimdışı teslimat",
  health: {
    unknown: "Henüz kontrol edilmedi",
    healthy: "Kullanılabilir",
    degraded: "Teslimat daha uzun sürebilir",
    unavailable: "Şu anda kullanılamıyor",
  },
  signup: {
    label: "Posta kutun ayarlanıyor",
    progress: "Posta kutun ayarlanıyor… İlk bağlantı, cihazın küçük bir güvenlik kontrolü yaptığı için biraz daha uzun sürebilir.",
    busy: "Posta kutusu yoğun, bu bir dakika sürebilir.",
  },
  section: "Posta kutusu",
  title: "Posta kutusu",
  description:
    "Yappers kapalıyken mesajlar burada bekler.",
  choicesLabel: "Posta kutunu seç",
  operator: "Yappers posta kutusu",
  recommended: "Önerilen",
  custom: "Özel bir posta kutusu",
  routeLabel: "Posta kutusu rotası (JSON)",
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
  checking: "Posta kutusu yapılandırması uygulanıyor…",
  apply: "Uygula",
  applied: "Posta kutusu ayarları uygulandı.",
  notSetUp: "Henüz kurulmadı",
  setupPending: "Posta kutusu kurulumu tamamlanmadı. Yeniden denemek için uygulamayı çevrimiçi tut.",
  loadError: "Posta kutusu ayarları yüklenemedi.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("tr", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Gelişmiş",
    change: "Posta kutusunu değiştir",
    account: "Hesap kimliğin",
    copy: "Hesap kimliğini kopyala",
    copied: "Hesap kimliği kopyalandı",
    choices: "Kullan",
    operator: "Yappers posta kutuları",
    custom: "Kendi sunucum",
    mixed: "Kendi sunucum + bir Yappers posta kutusu",
    recommend: "Ev sunucusu için önerilir. Seçim senin.",
    main: "Posta kutunu değiştirmek için ana cihazında aç.",
    route: "Sunucu bağlantısını veya posta kutusu yapılandırmasını yapıştır",
    check: "Posta kutusunu denetle",
    checking: "Denetleniyor…",
    review: "Değişikliği gözden geçir",
    probe: "Denetim, hesabın için yer ayırabilir ve geçici şifreli bir deneme oluşturabilir. Arkadaşlarına bildirim göndermez.",
    labels: ["Sunucu kimliği", "Sunucu yanıtı", "Hesaba izin verildi", "Hesap kabul edildi", "Deneme kaydedildi", "Deneme geri okundu"],
    passed: "Başarılı",
    failed: "Başarısız",
    pending: "Henüz denetlenmedi",
    checked: "Denetlendi",
    invalid: "Tek bir sunucunun bağlantısını veya yapılandırmasını yapıştır.",
    summary: "Arkadaşlarına yeni mesajları yeni posta kutuna bırakmaları bildirilecek. Telefon bildirimlerin bu kutudan gelecek. Hatalı veya güvenilir olmayan bir posta kutusu mesajların sana ulaşmasını engelleyebilir. Tek posta kutun kapalıysa arkadaşlarının mesajları, kutu açılana veya ikiniz de çevrimiçi olana kadar bekler.",
    phrase: "Ne yaptığımı biliyorum",
    prompt: "Bu değişikliği onaylamak için ifadeyi yaz.",
    confirm: "Posta kutusu değişikliğini onayla",
    requested: "Değişiklik istendi. Çevrimdışı cihazlar beklemede kalır.",
    error: "Değişiklik sürdürülemedi. Posta kutusunu yeniden denetle.",
    devicesPending: "cihaz bekliyor. Devam etmek için bu cihazlarda Yappers'ı aç.",
    reasons: {
      account_not_allowed: "Bu posta kutusu hesabına izin vermiyor. Hesap kimliğini izin listesine ekle, sonra yeniden denetle.",
      full: "Posta kutusu dolu.",
      identity: "Sunucu anahtarı bu yapılandırmayla eşleşmiyor.",
      check_failed: "Posta kutusu denetimi başarısız oldu.",
      check_too_soon: "Bu posta kutusunu yeniden denetlemeden önce bir dakika bekle.",
    },
    failures: ["Sunucu anahtarı bu yapılandırmayla eşleşmiyor.", "Posta kutusu yanıt vermedi.", "Bu posta kutusu hesabına izin vermiyor.", "Sunucu hesabın için yer ayırmayı reddetti.", "Posta kutusu denemeyi kaydetmedi.", "Kaydedilen deneme geri okunamadı."],
  },
};
