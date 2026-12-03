import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Banner do Space",
  coverLabel: "Capa",
  bannerHint: "Mostrado a todos os membros no topo da lista de canais. Até 1600 x 400 px, 400 KB.",
  coverHint: "Mostrada a todos os membros atrás do cabeçalho do canal. Até 1600 x 400 px, 400 KB.",
  choose: "Escolher imagem",
  replace: "Substituir imagem",
  remove: "Remover",
  save: "Salvar",
  saveFocal: "Salvar ponto focal",
  cancel: "Cancelar",
  opening: "Abrindo a imagem…",
  preparing: "Preparando a imagem…",
  saving: "Salvando…",
  saved: (banner: boolean): string => (banner ? "Banner salvo." : "Capa salva."),
  removed: (banner: boolean): string => (banner ? "Banner removido." : "Capa removida."),
  removeTitle: (banner: boolean): string => (banner ? "Remover o banner do Space?" : "Remover a capa do canal?"),
  removeDetail: (banner: boolean): string => (banner ? "Todos veem no lugar o ícone do Space ou a arte gerada dele." : "O cabeçalho do canal aparece sem imagem."),
  removeConfirm: (banner: boolean): string => (banner ? "Remover banner" : "Remover capa"),
  loading: "Buscando a imagem dos outros membros…",
  failed: "Ainda não foi possível buscar a imagem. Tentando de novo…",
  focalLabel: "Ponto focal",
  focalValue: (x: number, y: number): string => `Horizontal ${x}%, vertical ${y}%`,
  focalHelp: "Clique ou arraste na imagem, ou use as setas (Shift para passos pequenos), para escolher a parte que continua visível no recorte.",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Não foi possível reduzir esta imagem o bastante (400 KB). Tente outra.";
      case "unsupported":
        return "Este dispositivo não conseguiu preparar a imagem em um formato compatível.";
      case "aborted":
        return "A preparação da imagem foi cancelada.";
    }
  },
} as const;
