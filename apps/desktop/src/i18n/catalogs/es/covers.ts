import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Banner del Space",
  coverLabel: "Portada",
  bannerHint: "Se muestra a todos los miembros en la parte superior de la lista de canales. Hasta 1600 x 400 px, 400 KB.",
  coverHint: "Se muestra a todos los miembros detrás de la cabecera del canal. Hasta 1600 x 400 px, 400 KB.",
  choose: "Elegir imagen",
  replace: "Reemplazar imagen",
  remove: "Quitar",
  save: "Guardar",
  saveFocal: "Guardar punto focal",
  cancel: "Cancelar",
  opening: "Abriendo la imagen…",
  preparing: "Preparando la imagen…",
  saving: "Guardando…",
  saved: (banner: boolean): string => (banner ? "Banner guardado." : "Portada guardada."),
  removed: (banner: boolean): string => (banner ? "Banner quitado." : "Portada quitada."),
  removeTitle: (banner: boolean): string => (banner ? "¿Quitar el banner del Space?" : "¿Quitar la portada del canal?"),
  removeDetail: (banner: boolean): string => (banner ? "Todos verán en su lugar el icono del Space o su imagen generada." : "La cabecera del canal se mostrará sin imagen."),
  removeConfirm: (banner: boolean): string => (banner ? "Quitar banner" : "Quitar portada"),
  loading: "Obteniendo la imagen de otros miembros…",
  failed: "Aún no se pudo obtener la imagen. Reintentando…",
  focalLabel: "Punto focal",
  focalValue: (x: number, y: number): string => `Horizontal ${x} %, vertical ${y} %`,
  focalHelp: "Haz clic o arrastra sobre la imagen, o usa las flechas (Mayús para pasos pequeños), para elegir la parte que se mantiene visible al recortar.",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "No se pudo reducir esta imagen lo suficiente (400 KB). Prueba con otra.";
      case "unsupported":
        return "Este dispositivo no pudo preparar la imagen en un formato compatible.";
      case "aborted":
        return "Se canceló la preparación de la imagen.";
    }
  },
} as const;
