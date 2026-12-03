// The picker's search finds the icons of the topics channels are named after, in the six
// languages of the app: each topic lists words (English, Turkish, German, Spanish, French,
// Brazilian Portuguese) that must bring up an icon that fits it.

import { describe, expect, it } from "vitest";

import { GAME_ICONS } from "../icons/game/icons";
import { searchGameIcons } from "./iconPickerModel";

const TOPICS: ReadonlyArray<{ topic: string; icon: string | readonly string[]; words: readonly string[] }> = [
  { topic: "food", icon: "pizza", words: ["food", "yemek", "essen", "comida", "nourriture", "refeicao"] },
  { topic: "drink", icon: "coffee", words: ["drink", "icecek", "getrank", "bebida", "boisson"] },
  { topic: "tavern", icon: "log-cabin", words: ["tavern", "pub", "kneipe", "taberna", "auberge", "estalagem"] },
  { topic: "dice", icon: "dice", words: ["dice", "zar", "wurfel", "dado"] },
  { topic: "games", icon: "gamepad", words: ["game", "oyun", "spiel", "juego", "jeu", "jogo"] },
  { topic: "sword", icon: "broadsword", words: ["sword", "kilic", "schwert", "espada", "epee"] },
  { topic: "shield", icon: "round-shield", words: ["shield", "kalkan", "schild", "escudo", "bouclier"] },
  { topic: "map", icon: "treasure-map", words: ["map", "harita", "karte", "mapa", "carte"] },
  { topic: "music", icon: "guitar", words: ["music", "muzik", "musik", "musica", "musique"] },
  { topic: "art", icon: "palette", words: ["art", "sanat", "kunst", "arte", "peinture", "pintura"] },
  { topic: "code", icon: "laptop", words: ["code", "kod", "programmieren", "programacion", "programmation", "programacao"] },
  { topic: "sports", icon: "trophy", words: ["sport", "spor", "deporte", "esporte"] },
  { topic: "travel", icon: "compass", words: ["travel", "seyahat", "reise", "viaje", "voyage", "viagem"] },
  { topic: "city", icon: "village", words: ["city", "sehir", "stadt", "ciudad", "ville", "cidade"] },
  { topic: "events", icon: "party-popper", words: ["event", "etkinlik", "veranstaltung", "evento", "evenement"] },
  { topic: "calendar", icon: "hourglass", words: ["calendar", "takvim", "kalender", "calendario", "calendrier"] },
  { topic: "announcements", icon: "horn", words: ["announcement", "duyuru", "ankundigung", "anuncio", "annonce"] },
  { topic: "rules", icon: "scroll", words: ["rules", "kurallar", "regeln", "reglas", "regles", "regras"] },
  { topic: "book", icon: "open-book", words: ["book", "kitap", "buch", "libro", "livre", "livro"] },
  { topic: "help", icon: "lantern", words: ["help", "yardim", "hilfe", "ayuda", "aide", "ajuda"] },
  { topic: "media", icon: "popcorn", words: ["movie", "sinema", "kino", "cine", "film", "filme"] },
  { topic: "photos", icon: ["mountains", "sunrise"], words: ["photo", "fotograf", "bild", "imagen", "image", "imagem"] },
  { topic: "memes", icon: "theater-masks", words: ["meme", "komik", "lustig", "gracioso", "drole", "engracado"] },
  { topic: "voice", icon: "microphone", words: ["voice", "ses", "stimme", "voz", "voix"] },
  { topic: "headphones", icon: "headphones", words: ["headphones", "kulaklik", "kopfhorer", "auriculares", "casque", "fones"] },
  { topic: "study", icon: "open-book", words: ["study", "ders", "lernen", "estudio", "etude", "estudo"] },
  { topic: "finance", icon: "coins", words: ["finance", "para", "geld", "dinero", "argent", "dinheiro"] },
];

describe("searching the icons by topic", () => {
  for (const { topic, icon, words } of TOPICS) {
    const expected = typeof icon === "string" ? [icon] : icon;
    it(`${topic}: every language's word finds a fitting icon`, () => {
      for (const word of words) {
        const ids = searchGameIcons(GAME_ICONS, word).map((entry) => entry.id);
        expect(expected.some((id) => ids.includes(id)), `${word} -> ${expected.join("/")}`).toBe(true);
      }
    });
  }

  it("finds a word typed with its accents or the Turkish dotless i", () => {
    const ids = (query: string) => searchGameIcons(GAME_ICONS, query).map((entry) => entry.id);
    expect(ids("Getränk")).toContain("coffee");
    expect(ids("événement")).toContain("party-popper");
    expect(ids("Yardım")).toContain("lantern");
    expect(ids("müzik")).toContain("guitar");
  });

  it("keeps every shipped id and gives no icon an unreadable search word", () => {
    for (const [id, icon] of Object.entries(GAME_ICONS)) {
      expect(id).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*$/u);
      for (const tag of icon.tags) expect(tag, id).toMatch(/^[a-z0-9-]+$/u);
    }
  });
});
