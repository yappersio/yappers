// Turkish catalog mirror of ../en/iconPicker.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const iconPickerMessages: MessageCatalog["iconPicker"] = {
  label: "Simgeler",
  searchLabel: "Simge ara",
  searchPlaceholder: "Ada veya anahtar kelimeye göre ara",
  clearSearch: "Aramayı temizle",
  categoriesLabel: "Simge kategorileri",
  all: "Tümü",
  none: "Simge yok",
  categories: {
    roles: "Roller ve rütbeler",
    magic: "Büyü",
    creatures: "Yaratıklar",
    nature: "Doğa",
    objects: "Nesneler",
    play: "Müzik ve oyun",
    craft: "Zanaat ve teknoloji",
    places: "Mekânlar",
    food: "Yemek ve eğlence",
  },
  resultCount: (count: number) => (count === 1 ? "1 simge" : `${count} simge`),
  categoryMatches: (name: string, count: number) => `${name}, ${count} eşleşme`,
  empty: "Eşleşen simge yok. Başka bir sözcük veya kategori dene.",
  loading: "Simgeler yükleniyor",
  failed: "Simgeler yüklenemedi.",
};
