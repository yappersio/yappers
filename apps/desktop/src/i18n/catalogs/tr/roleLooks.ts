// Turkish catalog mirror of ../en/roleLooks.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const roleLooksMessages: MessageCatalog["roleLooks"] = {
  colorLabel: "Renk",
  colorDescription:
    "Bu roldekilerin adları bu renkte görünür. Okunması zor yerlerde biraz değişir.",
  colorNone: "Renk yok",
  colorCustomLabel: "Özel renk",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "#3498DB gibi bir renk gir.",
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Turkuaz";
      case "green":
        return "Yeşil";
      case "blue":
        return "Mavi";
      case "purple":
        return "Mor";
      case "pink":
        return "Pembe";
      case "yellow":
        return "Sarı";
      case "orange":
        return "Turuncu";
      case "red":
        return "Kırmızı";
      case "deepTeal":
        return "Koyu turkuaz";
      case "deepGreen":
        return "Koyu yeşil";
      case "deepBlue":
        return "Koyu mavi";
      case "deepPurple":
        return "Koyu mor";
      case "deepPink":
        return "Koyu pembe";
      case "gold":
        return "Altın";
      case "deepOrange":
        return "Koyu turuncu";
      case "deepRed":
        return "Koyu kırmızı";
      default:
        return "Renk";
    }
  },
  badgeLabel: "Rozet",
  badgeDescription:
    "Adın yanında küçük bir simge. Üzerine gelince rolün adı görünür.",
  badgeNone: "Rozet yok",
  badgeChoose: "Rozet seç",
  badgeChange: "Rozeti değiştir",
  badgeRemove: "Rozeti kaldır",
  badgeMissing: "Bu rozet artık simge kitaplığında yok. Başka bir tane seç ya da kaldır.",
  hoistLabel: "Üyeleri ayrı göster",
  hoistDescription: "Bu roldekiler üye listesinde ayrı bir grupta görünür.",
  previewLabel: "Önizleme",
  previewAdjusted: "Okunabilir kalması için bu görünümde biraz ayarlandı.",

  hoistedTag: "Ayrı gösterilir",

  roleDeletedTitle: "Bu rol silindi",
  roleDeletedDetail: "Sen düzenlerken biri sildi; kaydedilecek bir şey kalmadı.",
  roleChangedTitle: "Bu rol başka yerde değişti",
  roleChangedDetail: "Kaydedersen o değişikliklerin yerine burada gördüklerin geçer.",
};
