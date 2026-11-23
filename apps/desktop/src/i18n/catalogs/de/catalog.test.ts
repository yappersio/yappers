import { enCatalog } from "../en";
import { describeCatalogParity } from "../catalogParity";
import { deCatalog } from "./index";

describeCatalogParity("German", enCatalog, deCatalog, { translated: true });
