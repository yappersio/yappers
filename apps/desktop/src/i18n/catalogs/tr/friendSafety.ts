import type { MessageCatalog } from "../../types";

export const friendSafetyMessages: MessageCatalog["friendSafety"] = {
  verify: "Güvenlik kelimelerini doğrula",
  title: "Güvenlik kelimeleri",
  tipLabel: "Güvenlik kelimeleri neyi kontrol eder",
  tip: (name: string) =>
    `İki satır altı kelimeyi ${name} ile karşılaştır. Eşleşiyorsa kimse hesap anahtarını değiştirmedi.`,
  yourWords: "Senin kelimelerin",
  friendWords: (name: string) => `${name} kişisinin kelimeleri`,
  intro: (name: string) =>
    `İki satırı ${name} ile yüz yüze ya da aramada karşılaştır. Eşleşiyorsa arada kimse yok.`,
  match: "Eşleşiyor — doğrulandı olarak işaretle",
  mismatch: "Eşleşmiyor",
  mismatchTitle: "Bu sohbete henüz güvenme",
  mismatchBody:
    "Kelimeler eşleşmiyor. Biri hesap anahtarını değiştirmiş olabilir. Kodunu nasıl aldığını kontrol et; emin değilsen arkadaşı çıkar.",
  close: "Kapat",
  verified: "Doğrulandı",
  verifiedBody: "Bu kelimeler eşleşti. İstediğin zaman yeniden kontrol edebilirsin.",
  removeVerification: "Doğrulamayı kaldır",
  loading: "Güvenlik kelimeleri okunuyor…",
  loadFailed: "Güvenlik kelimeleri okunamadı.",
  saveFailed: "Bu değişiklik kaydedilmedi.",
};
