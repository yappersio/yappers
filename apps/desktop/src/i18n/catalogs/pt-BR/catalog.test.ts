import { enCatalog } from "../en";
import { describeCatalogParity } from "../catalogParity";
import { ptBrCatalog } from "./index";

describeCatalogParity("Portuguese (Brazil)", enCatalog, ptBrCatalog, { translated: true });
