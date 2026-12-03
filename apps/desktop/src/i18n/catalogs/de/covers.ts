import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Space-Banner",
  coverLabel: "Titelbild",
  bannerHint: "Wird allen Mitgliedern oben in der Kanalliste gezeigt. Bis zu 1600 x 400 px, 400 KB.",
  coverHint: "Wird allen Mitgliedern hinter der Kanalkopfzeile gezeigt. Bis zu 1600 x 400 px, 400 KB.",
  choose: "Bild wählen",
  replace: "Bild ersetzen",
  remove: "Entfernen",
  save: "Speichern",
  saveFocal: "Fokuspunkt speichern",
  cancel: "Abbrechen",
  opening: "Bild wird geöffnet…",
  preparing: "Bild wird vorbereitet…",
  saving: "Wird gespeichert…",
  saved: (banner: boolean): string => (banner ? "Banner gespeichert." : "Titelbild gespeichert."),
  removed: (banner: boolean): string => (banner ? "Banner entfernt." : "Titelbild entfernt."),
  removeTitle: (banner: boolean): string => (banner ? "Das Space-Banner entfernen?" : "Das Kanal-Titelbild entfernen?"),
  removeDetail: (banner: boolean): string => (banner ? "Alle sehen stattdessen das Symbol des Space oder seine erzeugte Grafik." : "Die Kanalkopfzeile wird ohne Bild gezeigt."),
  removeConfirm: (banner: boolean): string => (banner ? "Banner entfernen" : "Titelbild entfernen"),
  loading: "Bild wird von anderen Mitgliedern geladen…",
  failed: "Das Bild konnte noch nicht geladen werden. Neuer Versuch…",
  focalLabel: "Fokuspunkt",
  focalValue: (x: number, y: number): string => `Horizontal ${x} %, vertikal ${y} %`,
  focalHelp: "Klicke oder ziehe auf das Bild oder nutze die Pfeiltasten (Umschalt für kleine Schritte), um den Teil zu wählen, der beim Zuschneiden sichtbar bleibt.",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Dieses Bild konnte nicht klein genug gemacht werden (400 KB). Versuche ein anderes.";
      case "unsupported":
        return "Dieses Gerät konnte das Bild nicht in einem unterstützten Format vorbereiten.";
      case "aborted":
        return "Das Vorbereiten des Bildes wurde abgebrochen.";
    }
  },
} as const;
