// One place that turns the validator's codes into the reader's language.
// Token names stay technical on purpose: they are what a theme author edits.

import type { MessageCatalog } from "../../i18n/types";
import { THEME_MAX_BYTES, type ThemeError } from "../../shared/theme/themeData";

type ThemeCopy = MessageCatalog["appearance"]["theme"]["errors"];

export function themeErrorText(copy: ThemeCopy, error: ThemeError): string {
  switch (error.code) {
    case "size": return copy.size(THEME_MAX_BYTES / 1024);
    case "json": return copy.json;
    case "shape":
    case "format":
    case "base":
    case "scheme":
    case "look":
    case "colours":
    case "empty":
    case "name":
    case "author":
      return copy[error.code];
    case "token": return copy.token(error.token ?? "");
    case "value": return copy.value(error.token ?? "");
    case "forbidden": return copy.forbidden(error.token ?? "");
    case "cycle": return copy.cycle(error.token ?? "");
    case "structure": return copy.structure(error.token ?? "structure");
    case "contrast":
      return copy.contrast(
        error.token ?? "",
        error.target ?? "",
        String(error.ratio ?? "?"),
        String(error.floor ?? "?"),
      );
  }
}
