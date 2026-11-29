import {
  stickerCatalogFetch,
  stickerCatalogInstall,
  type StickerCatalog,
  type StickerCatalogPack,
} from "../../bridge/stickerCatalogBridge";
import {
  usePersonalStickers,
  type CatalogPackInstall,
  type PersonalPack,
} from "./personalStickerStore";
import {
  autoUpdateDue,
  useStickerCatalogSettings,
} from "./stickerCatalogSettings";

/**
 * Compare two `MAJOR.MINOR.PATCH[-pre]` versions the way the catalog's
 * validator reads them. Answers < 0 when `left` is older, 0 when equal.
 */
export function compareCatalogVersions(left: string, right: string): number {
  const parse = (value: string) => {
    const dash = value.indexOf("-");
    const core = dash < 0 ? value : value.slice(0, dash);
    const pre = dash < 0 ? null : value.slice(dash + 1);
    return { parts: core.split(".").map((part) => Number(part)), pre };
  };
  const a = parse(left);
  const b = parse(right);
  for (let index = 0; index < 3; index += 1) {
    const difference = (a.parts[index] ?? 0) - (b.parts[index] ?? 0);
    if (difference !== 0) return difference < 0 ? -1 : 1;
  }
  if (a.pre === b.pre) return 0;
  if (a.pre === null) return 1;
  if (b.pre === null) return -1;
  return a.pre < b.pre ? -1 : 1;
}

/** The installed catalog pack for a catalog id, when this account has it. */
export function installedCatalogPack(
  packs: readonly PersonalPack[],
  catalogId: string,
): PersonalPack | undefined {
  return packs.find((pack) => pack.catalog?.id === catalogId);
}

/** The catalog entries newer than the version this account already installed. */
export function catalogUpdateCandidates(
  available: readonly StickerCatalogPack[],
  installed: readonly PersonalPack[],
): StickerCatalogPack[] {
  const held = new Map(
    installed.flatMap((pack) => (pack.catalog === undefined ? [] : [[pack.catalog.id, pack.catalog.version] as const])),
  );
  return available.filter((pack) => {
    const version = held.get(pack.id);
    return version !== undefined && compareCatalogVersions(pack.version, version) > 0;
  });
}

/** What the auto-update needs from the outside, so a test can answer for it. */
export interface CatalogUpdateDeps {
  fetchCatalog(): Promise<StickerCatalog>;
  install(id: string): Promise<CatalogPackInstall>;
  installed(): readonly PersonalPack[];
  upsert(pack: CatalogPackInstall): void;
  now(): number;
}

function defaultDeps(): CatalogUpdateDeps {
  return {
    fetchCatalog: () => stickerCatalogFetch(false),
    install: (id) => stickerCatalogInstall(id),
    installed: () => usePersonalStickers.getState().document.packs,
    upsert: (pack) => {
      usePersonalStickers.getState().upsertCatalogPack(pack);
    },
    now: () => Date.now(),
  };
}

let running = false;

/**
 * Run the enabled daily check: at most once a day, no prompt, no request when
 * the switch is off or the privacy notice was never answered. Answers the ids
 * it updated (empty when nothing was due or something failed).
 */
export async function runStickerCatalogAutoUpdate(
  deps: CatalogUpdateDeps = defaultDeps(),
): Promise<string[]> {
  const preferences = useStickerCatalogSettings.getState().preferences;
  const now = deps.now();
  if (running || !autoUpdateDue(preferences, now)) return [];
  // Nothing installed from the catalog means nothing this check could update;
  // do not touch the network for an account that only has personal packs.
  const installed = deps.installed();
  if (!installed.some((pack) => pack.catalog !== undefined)) return [];
  running = true;
  try {
    let catalog;
    try {
      catalog = await deps.fetchCatalog();
    } catch {
      // Offline or privacy not answered: an automatic check never asks.
      return [];
    }
    const updated: string[] = [];
    for (const pack of catalogUpdateCandidates(catalog.packs, installed)) {
      try {
        const install = await deps.install(pack.id);
        deps.upsert(install);
        updated.push(pack.id);
      } catch {
        // One pack failing leaves the others and the installed copy alone.
      }
    }
    return updated;
  } finally {
    useStickerCatalogSettings.getState().recordCheck(now);
    running = false;
  }
}
