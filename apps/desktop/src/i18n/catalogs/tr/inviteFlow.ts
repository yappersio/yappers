// Turkish catalog mirror of ../en/inviteFlow.ts (see that file's own doc).

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";
import type { MessageCatalog } from "../../types";
import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages: MessageCatalog["inviteFlow"] = {
  title: "Kişi davet et",
  sendingTitle: "Davetler gönderiliyor",
  description: (spaceName: string) => `${spaceName} Space'ine insanları getir.`,
  sendingDescription: "Herkes kendi davetini bir mesaj olarak alır.",

  tabs: {
    label: "Davet yolları",
    friends: "Arkadaşlar",
    link: "Bağlantı ya da kod",
  },

  picker: {
    label: "Davet edilecek arkadaşlar",
    search: "Arkadaş ara",
    clearSearch: "Aramayı temizle",
    noMatch: (query: string) => `“${query}” ile eşleşen arkadaş yok.`,
    optionCount: (count: number) => `${count} arkadaş`,
    hint: "Seçtiğin herkes kendi davetini bir mesaj olarak alır.",
    pickedCount: (count: number) => `${count} kişi seçildi`,
    invite: (count: number) => (count <= 0 ? "Davet et" : `${count} kişiyi davet et`),
    checking: "Space'te kimlerin olduğu kontrol ediliyor…",
    checkFailed: "Space'te kimlerin olduğu kontrol edilemedi.",
    checkRetry: "Yeniden dene",
    noFriends: "Henüz davet edecek arkadaşın yok. Kişiler'den arkadaş ekle.",
    everyoneIn: "Bütün arkadaşların zaten bu Space'te.",
    otherTab: "Onun yerine bağlantı ya da kod paylaş",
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
      return `${people.length} kişi dışarıda kaldı: Space'e katıldılar ya da artık uygun değiller.`;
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
          return "Ulaştı";
        case "failed":
          return "Gönderilemedi";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Davet gönderiliyor…";
        case "queued":
          return "Çevrimiçi olduğunda ona ulaşır.";
        case "delivered":
          return "Daveti aldı.";
      }
    },
    retry: "Yeniden dene",
    retryLabel: (name: string) => `${name} için daveti yeniden dene`,
    retryAll: "Başarısızları yeniden dene",
    back: "Geri",
    progress: (done: number, total: number) => `${total} kişiden ${done} tamam`,
    failure: (code: string): string => {
      switch (code) {
        case "invite_already_member":
          return "Bu arada Space'e katıldı.";
        case "invite_blocked":
          return "Onu engellediğin için davet gönderilmedi.";
        case "invite_not_friend":
          return "Artık arkadaşın değil.";
        case "invite_revoked":
          return "Bu daveti gönderilmeden önce iptal ettin.";
        case "scoped_not_found":
          return "Bu Space artık yok.";
        case "scoped_not_member":
          return "Artık bu Space'te değilsin.";
        case "scoped_rejected":
          return "Artık bu Space'e kimseyi davet edemezsin.";
        case "scoped_invalid_input":
          return "Bu davet geçerli değil.";
        case "scoped_network_unavailable":
          return "Ağ henüz hazır değil. Biraz sonra yeniden dene.";
        case "packet_payload_too_large":
          return "Davet göndermek için fazla uzun.";
        case "packet_network_unavailable":
        case "packet_delivery_failed":
          return "Mesaj bu cihazda sıraya alınamadı.";
        case "delivery_failed":
          return "Mesaj iletilemedi.";
        case "delivery_expired":
          return "Mesajın süresi iletilmeden doldu.";
        case "delivery_unavailable":
          return "Ona ulaşılamadı.";
        case "delivery_ignored":
        case "delivery_blocked":
          return "Bunu alamıyor.";
        default:
          return (
            platformVaultErrorMessage(code) ??
            shortCodeErrorMessage(code) ??
            "Davet gönderilemedi."
          );
      }
    },
  },

  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${summary.total} davetten ${sent} tanesi gönderildi, ${summary.failed} tanesi olmadı. Onları yeniden denemek için Davet et'e bas.`;
    }
    if (summary.queued === 0) {
      return summary.total === 1 ? "Davet ulaştı." : `${summary.total} davetin hepsi ulaştı.`;
    }
    if (summary.delivered === 0) {
      return summary.total === 1
        ? "Davet gönderildi. Çevrimiçi olduğunda ona ulaşır."
        : `${summary.total} davet gönderildi. Her biri kişisi çevrimiçi olunca ulaşır.`;
    }
    return `${summary.total} davet gönderildi: ${summary.delivered} tanesi ulaştı, ${summary.queued} tanesi kişileri çevrimiçi olunca ulaşacak.`;
  },
  dismissSummary: "Kapat",
  toastTitle: (failed: number): string =>
    failed > 0 ? "Bazı davetler gitmedi" : "Davetler gönderildi",

  share: {
    policyLoading: "Bu Space'in kimleri aldığı kontrol ediliyor…",
    preparing: "Davet kodu hazırlanıyor…",
    retry: "Yeniden dene",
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
    thisSpace: "bu Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Kodu olan herkes hemen katılır."
        : "Kodu olan herkes katılmak için istek gönderebilir.",
    copyText: "Davet metnini kopyala",
    copied: "Kopyalandı",
    copyFailed: "Panoya kopyalanamadı.",
    copiedWithoutLink: "Tam bağlantı şu an hazırlanamadığı için onsuz kopyalandı.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `${spaceName} Space'ine Yappers'da katıl!`,
        `Yappers'ı aç, “${joinLabel}” seçeneğini seç ve şu kodu yaz: ${code}`,
        ...(link === null ? [] : ["Bağlantıyı mı tercih edersin? Aynı yere şunu yapıştır:", link]),
      ].join("\n"),
    showLink: "Tam bağlantıyı göster",
    hideLink: "Tam bağlantıyı gizle",
    linkLabel: "Tam bağlantı",
    linkPreparing: "Bağlantı hazırlanıyor…",
    qr: (code: string) => `${code} için QR`,
    revoke: "Kodu iptal et",
    revokeTitle: "Bu davet kodu iptal edilsin mi?",
    revokeDetail: "Birkaç dakika içinde çalışmaz olur. Yenisini oluşturabilirsin.",
    revokeConfirm: "Kodu iptal et",
    revoked: "Kod iptal edildi.",
    newCode: "Yeni kod",
    expiredNotice: "Bu kodun süresi dolmuş.",
  },

  sent: {
    heading: "Gönderdiğin davetler",
    loading: "Gönderdiğin davetler okunuyor…",
    none: "Bu Space'e henüz kimseye davet göndermedin.",
    unavailable: "Davetlerin şu an okunamıyor.",
    partial: "Bazı kayıtlar okunamadı; bu listede eksik davet olabilir.",
    partialMore: "Şimdiye kadar okunan davetler gösteriliyor. Daha eskileri gelebilir.",
    more: "Daha fazlasına bak",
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
          return "Mesaj ulaştı.";
        case "failed":
          return "Mesaj gönderilmedi.";
        case "unknown":
          return "Ulaşıp ulaşmadığı bilinmiyor.";
      }
    },
    copy: "Kodu kopyala",
    copyLabel: (name: string) => `${name} için kodu kopyala`,
    copyLabelSomeone: "Tek kişilik kodu kopyala",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `${spaceName} Space'ine Yappers'da katıl! Bu kod sadece senin için yapıldı.`,
        `Yappers'ı aç, “${joinLabel}” seçeneğini seç ve şunu yaz: ${code}`,
      ].join("\n"),
    revoke: "İptal et",
    revokeLabel: (name: string) => `${name} için daveti iptal et`,
    revokeLabelSomeone: "Bu daveti iptal et",
    revokeTitle: (name: string) => `${name} için davet iptal edilsin mi?`,
    revokeTitleSomeone: "Bu davet iptal edilsin mi?",
    revokeDetail:
      "Davet ve ona ait her kod çalışmaz olur. Daveti taşıyan bir mesaj olduğu yerde kalır ama artık kimseyi içeri almaz.",
    revokeConfirm: "Daveti iptal et",
  },
};
