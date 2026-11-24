import { enCatalog } from "../en";
import { describeCatalogParity } from "../catalogParity";
import { esCatalog } from "./index";

describeCatalogParity("Spanish", enCatalog, esCatalog, { translated: true });
