import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/inviteFlow.ts (see that file's own doc).

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";
import type { MessageCatalog } from "../../types";



/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages: MessageCatalog["inviteFlow"] = {
  title: "Kişi davet et",
  sendingTitle: "Davetler gönderiliyor",
  description: (spaceName: string) => `${spaceName} Space'ine kişi davet et.`,
  sendingDescription: "Herkes davetini mesaj olarak alır.",

  tabs: {
    label: "Davet yolları",
    friends: "Arkadaşlar",
    link: "Kod / bağlantı",
  },

  picker: {
    label: "Davet edilecek arkadaşlar",
    search: "Arkadaş ara",
    clearSearch: "Temizle",
    noMatch: (query: string) => `“${query}” ile eşleşen arkadaş yok.`,
    optionCount: (count: number) => `${count} arkadaş`,
    hint: "Her arkadaş davetini mesaj olarak alır.",
    pickedCount: (count: number) => `${count} kişi seçildi`,
    inviteSelected: (count: number) => `${count} seçileni davet et`,
    inviteOne: "Davet et",
    inviteOneLabel: (name: string) => `${name} kişisini davet et`,
    sendingOne: (name: string) => `${name} kişisine davet gönderiliyor…`,
    sentOne: "Gönderildi",
    sentOneLabel: (name: string) => `${name} kişisine davet gönderildi`,
    checking: "Space'te kimlerin olduğu kontrol ediliyor…",
    checkFailed: "Space'te kimlerin olduğu kontrol edilemedi.",
    checkRetry: "Tekrar dene",
    noFriends: "Davet edecek arkadaşın yok. Kişiler'den arkadaş ekle.",
    everyoneIn: "Bütün arkadaşların zaten bu Space'te.",
    otherTab: "Bağlantı ya da kod paylaş",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} zaten bu Space'te, bu yüzden davet gönderilmedi.`;
          case "blocked":
            return `${name} kişisini engellediğin için davet gönderilmedi.`;
          case "not_friend":
            return `${name} artık arkadaşın olmadığı için davet gönderilmedi.`;
        }
      }
      return `${people.length} kişi eklenmedi: zaten Space'teler ya da artık davet edilemezler.`;
    },
  },

  sending: {
    listLabel: "Davet durumu",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Gönderiliyor";
        case "queued":
          return "Sırada";
        case "delivered":
          return "Teslim edildi";
        case "failed":
          return "Gönderilemedi";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Davet gönderiliyor…";
        case "queued":
          return "Çevrimiçi olunca teslim edilir.";
        case "delivered":
          return "Daveti aldı.";
      }
    },
    retry: "Tekrar dene",
    retryLabel: (name: string) => `${name} için daveti tekrar dene`,
    retryAll: "Gitmeyenleri gönder",
    back: "Geri",
    progress: (done: number, total: number) => `${total} kişiden ${done} tamam`,
    failure: (code: string): string => commandErrorMessage("tr", code, "inviteFlow.failure"),
  },

  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${summary.total} davetten ${sent} tanesi gitti, ${summary.failed} tanesi gitmedi. Tekrar için “Davet et”e bas.`;
    }
    if (summary.queued === 0) {
      return summary.total === 1 ? "Davet teslim edildi." : `${summary.total} davetin hepsi teslim edildi.`;
    }
    if (summary.delivered === 0) {
      return summary.total === 1
        ? "Davet gönderildi. Çevrimiçi olunca teslim edilir."
        : `${summary.total} davet gönderildi. Kişiler çevrimiçi olunca ulaşır.`;
    }
    return `${summary.total} davet gönderildi: ${summary.delivered} tanesi teslim edildi, ${summary.queued} tanesi yolda.`;
  },
  dismissSummary: "Kapat",
  toastTitle: (failed: number): string =>
    failed > 0 ? "Bazı davetler gitmedi" : "Davetler gönderildi",

  share: {
    policyLoading: "Bu Space'in katılım ayarı yükleniyor…",
    preparing: "Davet kodu hazırlanıyor…",
    retry: "Tekrar dene",
    works: (remaining: Remaining, until: string): string => {
      switch (remaining.unit) {
        case "expired":
          return "Bu kodun süresi dolmuş.";
        case "minutes":
          return `${remaining.count} dakika daha geçerli (bitiş: ${until}).`;
        case "hours":
          return `${remaining.count} saat daha geçerli (bitiş: ${until}).`;
        case "days":
          return `${remaining.count} gün daha geçerli (bitiş: ${until}).`;
      }
    },
    worksUntilRevoked: "İptal edene kadar geçerli.",
    thisSpace: "bu Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Kodu olan herkes hemen katılır."
        : "Kodu olan herkes katılmak için istek gönderebilir.",
    copyText: "Daveti kopyala",
    copied: "Kopyalandı",
    copyFailed: "Panoya kopyalanamadı.",
    copiedWithoutLink: "Kopyalandı ama tam bağlantı olmadan.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Yappers'ta ${spaceName} Space'ine katıl!`,
        `Yappers'ı aç, “${joinLabel}” seçeneğini seç ve şu kodu yapıştır: ${code}`,
        ...(link === null ? [] : ["Ya da aynı yere bu bağlantıyı yapıştır:", link]),
      ].join("\n"),
    showLink: "Tam bağlantı",
    hideLink: "Tam bağlantıyı gizle",
    linkLabel: "Tam bağlantı",
    linkPreparing: "Bağlantı hazırlanıyor…",
    qr: (code: string) => `${code} için QR`,
    revoke: "Kodu iptal et",
    revokeTitle: "Davet kodu iptal edilsin mi?",
    revokeDetail: "Artık kimseyi kabul etmez. Yenisini oluşturabilirsin.",
    revokeConfirm: "Kodu iptal et",
    revoked: "Kod iptal edildi.",
    newCode: "Yeni kod",
    expiredNotice: "Bu kodun süresi dolmuş.",
    shortCodeLabel: "Kısa kod",
    lookupCodeLabel: "YAPPERS kodu",
    shareLinkLabel: "Bağlantı",
    lifetimeLabel: "Kısa kodun geçerlilik süresi",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 gün";
        case "week":
          return "7 gün";
        case "month":
          return "30 gün";
        case "never":
          return "Süresiz";
      }
    },
    neverWarning: "Süresi dolmayan bir kod zamanla tahmin edilebilir ya da yayılabilir.",
    neverTipLabel: "Süresiz kod neden daha riskli",
    neverTip: "Süresi dolmayan bir kod zamanla tahmin edilebilir ya da yayılabilir; bu da spam katılma istekleri getirebilir. Kodu istediğin zaman yenileyebilirsin, katılma onayını açmak da yabancıları dışarıda tutar.",
    approvalHint: "Yabancıları dışarıda tutmak için Space ayarlarından katılma onayını aç.",
    rotate: "Kodu yenile",
    rotateTitle: "Kısa kod yenilensin mi?",
    rotateDetail: "Yeni bir kısa kod alırsın ve eski kod yeni aramalar için çalışmayı bırakır. Eski kodu daha önce kullanmış kişilerin erişimi yalnızca kodu iptal ederek (Kodu iptal et) kesilir. YAPPERS kodu ve tam bağlantı çalışmaya devam eder.",
    rotateConfirm: "Kodu yenile",
    lifetimeTitle: "Kısa kodun süresi değişsin mi?",
    lifetimeDetail: "Bu yeni bir kısa kod oluşturur ve şimdiki çalışmayı bırakır. YAPPERS kodu ve tam bağlantı çalışmaya devam eder.",
    lifetimeConfirm: "Yeni kod oluştur",
    shortEnded: "Kısa kodun süresi doldu. YAPPERS kodu ve bağlantı hâlâ çalışıyor.",
    newShortCode: "Yeni kısa kod",
  },

  sent: {
    heading: "Gönderdiğin davetler",
    loading: "Gönderdiğin davetler yükleniyor…",
    none: "Bu Space için henüz davet göndermedin.",
    unavailable: "Davetlerin şu an yüklenemiyor.",
    partial: "Bazı davetler okunamadı; eksik olabilir.",
    partialMore: "Şimdilik yüklenenler gösteriliyor. Daha eskileri de olabilir.",
    more: "Daha fazla göster",
    someone: "Biri",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Henüz kullanılmadı.";
        case "used":
          return "Katılmak için kullanıldı.";
        case "revoked":
          return "İptal edildi.";
        case "expired":
          return "Süresi doldu.";
        case "unusable":
          return "Artık kullanılamaz.";
        case "held":
          return "Burada geçerli değil.";
        case "unknown":
          return "Henüz kontrol edilmedi.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Mesaj gönderiliyor…";
        case "queued":
          return "Mesaj bu cihazda sırada.";
        case "delivered":
          return "Mesaj teslim edildi.";
        case "failed":
          return "Mesaj gönderilmedi.";
        case "unknown":
          return "Teslim durumu bilinmiyor.";
      }
    },
    copy: "Kodu kopyala",
    copyLabel: (name: string) => `${name} için kodu kopyala`,
    copyLabelSomeone: "Bir kişi için kodu kopyala",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Yappers'ta ${spaceName} Space'ine katıl! Bu kod yalnızca senin için.`,
        `Yappers'ı aç, “${joinLabel}” seçeneğini seç ve şunu yaz: ${code}`,
      ].join("\n"),
    revoke: "İptal et",
    revokeLabel: (name: string) => `${name} için daveti iptal et`,
    revokeLabelSomeone: "Bu daveti iptal et",
    revokeTitle: (name: string) => `${name} için davet iptal edilsin mi?`,
    revokeTitleSomeone: "Bu davet iptal edilsin mi?",
    revokeDetail:
      "Davet ve kodları artık çalışmaz.",
    revokeConfirm: "Daveti iptal et",
  },
};
