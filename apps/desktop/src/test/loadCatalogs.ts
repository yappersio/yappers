// Vitest setup: every catalog is loaded before a test renders, as the mount loads the device's
// locale before its first render (i18n/catalogs/loadCatalog.ts).
import { loadCatalog } from "../i18n/catalogs/loadCatalog";

await Promise.all([
  loadCatalog("tr"),
  loadCatalog("de"),
  loadCatalog("es"),
  loadCatalog("fr"),
  loadCatalog("pt-BR"),
]);
