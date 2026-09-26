// Dev-only preview entry (`npm run dev:preview`): before the app mounts,
// installs the mocked Tauri backend from `e2e/preview` for the scenario the
// URL names, applies the requested look and locale, and opens the product
// route the URL or the scenario names once the account is active. `main.tsx`
// imports this module dynamically and only when `import.meta.env.DEV` and
// the preview mode's `VITE_HUB_PREVIEW` flag are both set, so a production
// build never contains it.
//
// The URL contract itself (every `?param=`) lives in the pure, tested
// `previewUrl.ts`; this module is the one place that acts on it.

import { createElement, type ComponentType } from "react";
import { createRoot } from "react-dom/client";

import {
  installPreviewBackend,
  MOCKUP_EXPERIENCES,
  previewIds,
  resolveCatalogueScenario,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { productRouter } from "../app/router/router";
import {
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../app/router/routeDescriptors";
import { writeLocalePreference } from "../i18n/localePreference";
import { galleryViewForScenario, mountTokenGallery } from "../shared/theme/TokenGallery";
import type { DockLayout } from "../state/layout/schema";
import { installPreviewControls } from "./previewControls";
import { seedPreviewDock, seedPreviewLook, seedPreviewSpaceArt } from "./previewLook";
import { parsePreviewUrl } from "./previewUrl";

/** Every `mockup-<exp>` world's own Dock folder holding its accepted contacts, out of the way of its five-or-so Spaces. */
const MOCKUP_PEOPLE_FOLDER_ID = "mockup-people";

/**
 * A `mockup-<exp>` world's own Space places and Dock document, seeded before
 * `installPreviewBackend` mounts anything else. None of the six concept
 * mockups (docs/design/mockups) show a switcher item for a person or a
 * device: this account's devices are already zeroed for a mockup world
 * (`scenarios.mjs`'s `readySnapshot`), but its contacts stay -- message
 * authors, voice participants and the member panel all need them to show a
 * real name instead of an account id prefix (`fixtures/mockups.mjs`'s own
 * comment). `DesktopShell`'s own mount effect still reconciles every accepted
 * contact into the Dock (design-system 9.5, owner decision D12: the Dock
 * merges into the switcher) -- that is real product behaviour, not a preview
 * seam this module can skip -- so the best this seed can do is keep that
 * reconcile from scattering them across the rail: it pre-claims each Space
 * (in the mockup's own switcher order) individually, and every contact
 * together inside one folder, so reconcile finds nothing left "missing" to
 * scatter as loose, unfoldered icons.
 */
function seedMockupLocalState(scenario: PreviewScenarioName): void {
  if (!scenario.startsWith("mockup-")) return;
  const experience = MOCKUP_EXPERIENCES[scenario.slice("mockup-".length)];
  if (experience === undefined) return;
  seedPreviewSpaceArt(experience.places);
  const dock: DockLayout = {
    pinned: [],
    order: [
      ...experience.switcherOrder.map((spaceKey) => ({
        kind: "space" as const,
        spaceId: previewIds.space(spaceKey),
      })),
      { kind: "folder" as const, folderId: MOCKUP_PEOPLE_FOLDER_ID },
    ],
    folders: {
      [MOCKUP_PEOPLE_FOLDER_ID]: {
        label: "People",
        children: experience.contacts.map((contact) => ({
          kind: "contact" as const,
          accountId: contact.accountId,
        })),
      },
    },
    preferences: { placement: "left", density: "comfortable" },
  };
  seedPreviewDock(previewIds.localAccountId, dock);
}

/**
 * The account activation navigates the product router to `/home` with the
 * account's location state; the first such navigation is replaced by
 * `route`, carrying the same state, so any screen opens directly.
 */
function openRouteOnActivation(route: string): void {
  const unsubscribe = productRouter.subscribe((state) => {
    const accountId = readProductLocationAccount(state.location.state);
    if (accountId === null || state.location.pathname !== productRoutePaths.home) return;
    unsubscribe();
    queueMicrotask(() => {
      void productRouter.navigate(route, {
        replace: true,
        state: productLocationState(accountId),
      });
    });
  });
}

/** The page a non-token gallery id mounts: each wave-1 package owns its own. */
async function galleryPage(scenario: string): Promise<ComponentType> {
  switch (scenario) {
    case "gallery-overlays":
      return (await import("../test/gallery/OverlaysSection")).OverlaysSection;
    case "gallery-art":
      return (await import("../test/gallery/ArtSection")).ArtSection;
    case "gallery-composites":
      return (await import("../test/gallery/CompositesSection")).CompositesSection;
    default:
      return (await import("../test/PrimitiveFixture")).PrimitiveFixture;
  }
}

/**
 * Mounts a gallery page instead of the app, for every `gallery-*` scenario:
 * `gallery-tokens` and `gallery-picker` mount P1A's `TokenGallery`,
 * `gallery-primitives` P1B's `PrimitiveFixture`, and `gallery-overlays`,
 * `gallery-art` and `gallery-composites` the sections P1C, P1D and P1E own.
 * Each sits inside the i18n and appearance providers the app itself mounts,
 * in the same order.
 */
async function mountGallery(root: HTMLElement, scenario: string, locale: "en" | "tr"): Promise<void> {
  const view = galleryViewForScenario(scenario);
  if (view !== null) {
    mountTokenGallery(root, view, locale);
    return;
  }
  const [page, { HubMotionProvider }, { I18nProvider }, { StrictMode }] = await Promise.all([
    galleryPage(scenario),
    import("../shared/ui/motion/HubMotionProvider"),
    import("../i18n/I18nProvider"),
    import("react"),
  ]);
  // As `mountDesktopApp` and `TokenGallery` do: Turkish casing (İ, ı) and
  // hyphenation follow the document language, not the catalog.
  document.documentElement.lang = locale;
  createRoot(root).render(
    createElement(
      StrictMode,
      null,
      createElement(I18nProvider, {
        initialPreference: locale,
        systemLanguages: [locale],
        children: createElement(HubMotionProvider, null, createElement(page)),
      }),
    ),
  );
}

/** Runs the entry's default steps, or the ones `run=` names by id; `run=none` runs nothing. */
async function runCatalogueSteps(
  entry: ReturnType<typeof resolveCatalogueScenario>,
  run: string | null,
): Promise<void> {
  if (run === "none") return;
  const steps = run === null ? entry.steps : entry.runs?.[run];
  if (steps === undefined || steps.length === 0) return;
  await window.__HUB_PREVIEW__?.ready;
  await window.__HUB_PREVIEW__?.run(steps);
}

/** Installs the preview; returns whether `main.tsx` should still mount the desktop app itself. */
export function installPreview(root: HTMLElement): boolean {
  const params = parsePreviewUrl(window.location.search);

  if (params.locale !== null) writeLocalePreference(params.locale);
  // Before any mount, including the gallery's: seedPreviewLook applies to
  // <html> directly, so a gallery-* scenario (no AppearanceProvider in its
  // tree) still gets `look=` right.
  seedPreviewLook(params.look);

  if (params.scenario !== null && params.scenario.startsWith("gallery-")) {
    void mountGallery(root, params.scenario, params.locale ?? "en");
    return false;
  }

  const entry = resolveCatalogueScenario(params.scenario);
  const scenario: PreviewScenarioName = entry.world;
  seedMockupLocalState(scenario);
  const { defaultRoute } = installPreviewBackend({
    scenario,
    delayMs: params.delayMs,
    liveClock: params.liveClock,
    crowd: entry.crowd,
  });
  const installed = window.__HUB_PREVIEW__;
  if (installed !== undefined) {
    installPreviewControls({ scenario: installed.scenario, backend: installed.backend });
  }

  const route = params.route ?? entry.route ?? defaultRoute ?? null;
  if (route !== null && route !== productRoutePaths.home) {
    openRouteOnActivation(route);
  }

  void runCatalogueSteps(entry, params.run);
  return true;
}
