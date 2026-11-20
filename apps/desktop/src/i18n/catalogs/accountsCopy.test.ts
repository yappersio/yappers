import { describe, expect, it } from "vitest";

import { enCatalog } from "./en";
import { trCatalog } from "./tr";

// Spec #156 section 10.4: the accounts copy is fixed, in both languages.
describe("the accounts copy", () => {
  it("keeps the English strings as written", () => {
    const text = enCatalog.accounts;
    expect(text.menu).toEqual({ switch: "Switch account", add: "Add account", manage: "Manage accounts" });
    expect(text.status.switching("Work")).toBe("Switching to Work…");
    expect(text.status.preparing).toBe("Getting the account ready…");
    expect(text.status.busy).toBe("That account is still closing. Try again in a moment.");
    expect(text.tip.oneOnline).toBe(
      "One account is online at a time. The others collect messages and catch up when you switch back.",
    );
    expect(text.tip.wait).toBe("Messages wait up to 30 days for an account you are not using.");
    expect(text.confirm.call.title).toBe("Switch and leave the call?");
    expect(text.confirm.call.ok).toBe("Switch");
    expect(text.confirm.call.cancel).toBe("Stay");
    expect(text.rename.label).toBe("Name on this device");
    expect(text.rename.tip).toBe("Only you see this name.");
    expect(text.rename.toast).toBe("Name saved");
    expect(text.row.lastUsed("today")).toBe("Last used today");
    expect(text.row.attention).toBe("Needs attention");
    expect(text.row.setup).toBe("Not set up yet");
    expect(text.remove.title("Work")).toBe("Remove Work from this device?");
    expect(text.remove.body).toBe(
      "Its messages and keys on this device are deleted. To come back you need your recovery words or another device.",
    );
    expect(text.remove.ok).toBe("Remove");
    expect(text.remove.inactive).toBe("Switch to this account to remove it.");
    expect(text.remove.offline).toBe("Couldn't turn off its notifications. Remove anyway?");
    expect(text.remove.toast).toBe("Account removed");
    expect(text.whileInactive).toEqual({
      label: "While not in use",
      off: "Off",
      offHint: "Only push notifications reach it.",
      light: "Notices",
      lightHint: "Messages and calls arrive and notify you.",
      seeder: "Notices and sharing",
      seederHint:
        "Also keeps its Spaces and files available to others. Uses some bandwidth, pauses on battery or metered networks. Shows online if you share your status.",
      lockedHint: "Accounts with an app password only get push notifications.",
      unavailableHint: "Only push notifications reach it for now.",
      linkHint: "People in your Spaces may see that these accounts are on the same device.",
    });
    expect(text.startup.other).toBe("Use another account");
    expect(text.startup.remove).toBe("Remove this account from this device");
    expect(text.onboarding.back("Work")).toBe("Back to Work");
    expect(text.picker.title).toBe("Choose an account");
    expect(text.picker.autoOpen).toBe("Open at start");
    expect(text.picker.autoOpenFor("Deniz")).toBe("Open Deniz at start");
    expect(text.picker.unread(3)).toBe("3 unread");
    expect(text.picker.open("Work")).toBe("Start Work");
    expect(text.duplicate).toBe("This account is already on this device.");
    expect(text.notice.activity("Work")).toBe("New activity · Work");
    expect(text.notice.call("Work")).toBe("Call on Work");
    expect(text.notice.other).toBe("Another account may have new messages");
    expect(text.deadhandShortcut).toBe("Works while this account is the one in use.");
  });

  it("keeps the Turkish strings as written", () => {
    const text = trCatalog.accounts;
    expect(text.menu).toEqual({ switch: "Hesap değiştir", add: "Hesap ekle", manage: "Hesapları yönet" });
    expect(text.status.switching("Work")).toBe("Work hesabına geçiliyor…");
    expect(text.status.preparing).toBe("Hesap hazırlanıyor…");
    expect(text.status.busy).toBe("O hesap hâlâ kapanıyor. Birazdan yeniden dene.");
    expect(text.tip.oneOnline).toBe(
      "Aynı anda tek hesap çevrimiçi olur. Diğerleri mesajları biriktirir, geri döndüğünde yetişir.",
    );
    expect(text.tip.wait).toBe("Kullanmadığın hesabın mesajları en çok 30 gün bekler.");
    expect(text.confirm.call.title).toBe("Geçiş yapınca arama kapanır. Devam edilsin mi?");
    expect(text.confirm.call.ok).toBe("Geç");
    expect(text.confirm.call.cancel).toBe("Kal");
    expect(text.rename.label).toBe("Bu cihazdaki adı");
    expect(text.rename.tip).toBe("Bu adı yalnızca sen görürsün.");
    expect(text.rename.toast).toBe("Ad kaydedildi");
    expect(text.row.lastUsed("bugün")).toBe("Son kullanım bugün");
    expect(text.row.attention).toBe("İlgilenmen gerekiyor");
    expect(text.row.setup).toBe("Henüz kurulmadı");
    expect(text.remove.title("Work")).toBe("Work bu cihazdan kaldırılsın mı?");
    expect(text.remove.body).toBe(
      "Bu cihazdaki mesajları ve anahtarları silinir. Geri dönmek için kurtarma sözcüklerin ya da başka bir cihazın gerekir.",
    );
    expect(text.remove.ok).toBe("Kaldır");
    expect(text.remove.inactive).toBe("Kaldırmak için önce bu hesaba geç.");
    expect(text.remove.offline).toBe("Bildirimleri kapatılamadı. Yine de kaldırılsın mı?");
    expect(text.remove.toast).toBe("Hesap kaldırıldı");
    expect(text.whileInactive).toEqual({
      label: "Kullanılmadığında",
      off: "Kapalı",
      offHint: "Yalnızca anlık bildirimler gelir.",
      light: "Bildirimler",
      lightHint: "Mesaj ve aramalar gelir, sana haber verir.",
      seeder: "Bildirimler ve paylaşım",
      seederHint:
        "Ayrıca Space'lerini ve dosyalarını başkalarına açık tutar. Biraz internet kullanır, pilde veya kotalı ağda durur. Durumunu paylaşıyorsan çevrimiçi görünür.",
      lockedHint: "Uygulama şifresi olan hesaplara yalnızca anlık bildirim gelir.",
      unavailableHint: "Şimdilik yalnızca anlık bildirimler gelir.",
      linkHint: "Space'lerindeki kişiler bu hesapların aynı cihazda olduğunu görebilir.",
    });
    expect(text.startup.other).toBe("Başka hesaba geç");
    expect(text.startup.remove).toBe("Bu hesabı bu cihazdan kaldır");
    expect(text.onboarding.back("Work")).toBe("Work hesabına dön");
    expect(text.picker.title).toBe("Bir hesap seç");
    expect(text.picker.autoOpen).toBe("Açılışta aç");
    expect(text.picker.autoOpenFor("Deniz")).toBe("Deniz hesabını açılışta aç");
    expect(text.picker.unread(3)).toBe("3 okunmamış");
    expect(text.picker.open("Work")).toBe("Work hesabını başlat");
    expect(text.duplicate).toBe("Bu hesap bu cihazda zaten var.");
    expect(text.notice.activity("Work")).toBe("Yeni hareket · Work");
    expect(text.notice.call("Work")).toBe("Work hesabında arama");
    expect(text.notice.other).toBe("Başka bir hesabında yeni mesaj olabilir");
    expect(text.deadhandShortcut).toBe("Bu hesap kullanımdayken çalışır.");
  });
});
