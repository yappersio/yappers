import { enCatalog } from "../en";
import { describeCatalogParity } from "../catalogParity";
import { trCatalog } from "./index";

describeCatalogParity("Turkish", enCatalog, trCatalog, { translated: true });
