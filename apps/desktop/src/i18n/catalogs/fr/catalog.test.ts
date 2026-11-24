import { enCatalog } from "../en";
import { describeCatalogParity } from "../catalogParity";
import { frCatalog } from "./index";

describeCatalogParity("French", enCatalog, frCatalog, { translated: true });
