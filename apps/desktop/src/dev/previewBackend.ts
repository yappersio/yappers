// Explicit preview-mode entry: before the app mounts,
// installs the mocked Tauri backend from `e2e/preview` for the scenario the
// URL names, applies the requested look and locale, and opens the product
// route the URL or the scenario names once the account is active. `main.tsx`
// imports this module only when the preview mode's `VITE_HUB_PREVIEW` flag
// is set. Normal releases omit it; production memory builds use the same
// mocks with production React and no HMR/profiler instrumentation.
//
// The URL contract itself (every `?param=`) lives in the pure, tested
// `previewUrl.ts`; this module is the one place that acts on it.

import { createElement, type ComponentType } from "react";
import { createRoot } from "react-dom/client";

import {
  installPreviewBackend,
  previewIds,
  resolveCatalogueScenario,
  WORK_ACCOUNT_SLOT,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { productRouter } from "../app/router/router";
import {
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../app/router/routeDescriptors";
import { writeLocalePreference } from "../i18n/localePreference";
import type { Locale } from "../i18n/locale";
import { EXPRESSIONS_STORAGE_KEY } from "../features/expressions/personalStickerStore";
import { accountStorage } from "../shared/storage/scopedStorage";
import { galleryViewForScenario, mountTokenGallery } from "../shared/theme/TokenGallery";
import { installPreviewControls } from "./previewControls";
import { seedPreviewFullQuality, seedPreviewLook, seedPreviewRelayLabelsOff } from "./previewLook";
import { chooseOnboardingMode } from "../features/groups/chatPreferences";
import { openPersonProfile } from "../features/profile/PersonProfileModal";
import { setRecoverySource } from "../features/recovery/recoverySource";
import { seedMockupLocalState } from "./previewMockupSeed";
import { seedWorkspacePreview } from "./previewWorkspaceSeed";
import { parsePreviewUrl } from "./previewUrl";
import { installReactTimingRetention } from "./reactTimingRetention";
import { useHistoryRequestUi } from "../features/messages/historyRequest/ui";
import { beginSwitching } from "../features/accounts/switchingStore";

/**
 * The account activation navigates the product router to `/home` with the
 * account's location state; the first such navigation is replaced by
 * `route`, carrying the same state, so any screen opens directly.
 */
function openRouteOnActivation(route: string): void {
  const unsubscribe = productRouter.subscribe((state) => {
    const accountId = readProductLocationAccount(state.location.state);
    if (accountId === null || (state.location.pathname !== productRoutePaths.home && state.location.pathname !== "/messages/classic")) return;
    unsubscribe();
    queueMicrotask(() => {
      void productRouter.navigate(route, {
        replace: true,
        state: productLocationState(accountId),
      });
      // #182 preview fixtures: the share dialog opens itself so a screenshot at 320/375 px
      // reaches it without the drawer, which the phone layout hides.
      const share = /^\/messages\/classic\/([0-9a-f]{64})/.exec(route);
      const params = new URLSearchParams(window.location.search);
      if (share !== null && params.get("scenario")?.startsWith("history-share-dialog-")) {
        useHistoryRequestUi.getState().show(accountId, share[1], "Aiko Tanaka");
      }
    });
  });
}

/** The page a non-token gallery id mounts: each wave-1 package owns its own. */
async function galleryPage(scenario: string): Promise<ComponentType> {
  switch (scenario) {
    case "gallery-scene-parking":
      return (await import("../test/SceneParkingFixture")).SceneParkingFixture;
    case "gallery-overlays":
      return (await import("../test/gallery/OverlaysSection")).OverlaysSection;
    case "gallery-art":
      return (await import("../test/gallery/ArtSection")).ArtSection;
    case "gallery-composites":
      return (await import("../test/gallery/CompositesSection")).CompositesSection;
    case "gallery-link-maps":
      return (await import("../test/gallery/LinkMapsSection")).LinkMapsSection;
    default:
      return (await import("../test/PrimitiveFixture")).PrimitiveFixture;
  }
}

/**
 * Mounts a gallery page instead of the app, for every `gallery-*` scenario:
 * `gallery-tokens` and `gallery-picker` mount P1A's `TokenGallery`,
 * `gallery-primitives` P1B's `PrimitiveFixture`, and `gallery-overlays`,
 * `gallery-art` and `gallery-composites` the sections P1C, P1D and P1E own, and
 * `gallery-link-maps` the applied look's link maps in every state.
 * Each sits inside the i18n and appearance providers the app itself mounts,
 * in the same order.
 */
async function mountGallery(root: HTMLElement, scenario: string, locale: Locale): Promise<void> {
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

/** The preview account's own sticker document (its fixed slot's account storage), so My stickers and Favourites have content in the gifs worlds. */
function seedPreviewStickers(scenario: string | null): void {
  if (scenario === null || !scenario.startsWith("gifs")) return;
  try {
    accountStorage.setItem(
      EXPRESSIONS_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        stickers: [
          {
            id: "c".repeat(64),
            title: "Waving crab",
            width: 96,
            height: 96,
            encodedBytes: 12_288,
            createdAtMs: 1,
          },
        ],
        favourites: ["c".repeat(64)],
      }),
    );
  } catch {
    // A blocked store leaves the preview's pack-only view.
  }
}

/** Installs the preview; returns whether `main.tsx` should still mount the desktop app itself. */
export function installPreview(root: HTMLElement): boolean {
  if (import.meta.env.DEV) installReactTimingRetention();
  const params = parsePreviewUrl(window.location.search);

  if (params.locale !== null) writeLocalePreference(params.locale);
  // Before any mount, including the gallery's: seedPreviewLook applies to
  // <html> directly, so a gallery-* scenario (no AppearanceProvider in its
  // tree) still gets `look=` right.
  seedPreviewLook(params.look);
  // `?quality=full`: fidelity.mjs and motion.mjs's own launches (a fresh
  // profile every run) pass this so the graphics safety check never tunes
  // ambient/material down before either tool ever gets a frame.
  seedPreviewFullQuality(params.fullQuality);
  seedPreviewRelayLabelsOff(params.relayLabelsOff);
  seedPreviewStickers(params.scenario);
  if (params.chatMode !== null) chooseOnboardingMode(params.chatMode);

  if (params.scenario !== null && params.scenario.startsWith("gallery-")) {
    void mountGallery(root, params.scenario, params.locale ?? "en");
    return false;
  }

  const entry = resolveCatalogueScenario(params.scenario);
  const scenario: PreviewScenarioName = entry.world;
  seedMockupLocalState(scenario);
  seedWorkspacePreview(params.scenario, params.locale ?? "en");
  const { defaultRoute } = installPreviewBackend({
    scenario,
    previewId: params.scenario,
    delayMs: params.delayMs,
    liveClock: params.liveClock,
    crowd: entry.crowd,
    voiceIdle: entry.voiceIdle,
    salvage: entry.salvage,
    pairingApproval: entry.pairingApproval,
    pairingInvitation: entry.pairingInvitation,
  });
  const installed = window.__HUB_PREVIEW__;
  if (installed !== undefined) {
    installPreviewControls({ scenario: installed.scenario, backend: installed.backend });
  }
  if (scenario === "accounts-switching") {
    // The switch status is a click-to-reload state; the capture starts after the
    // first snapshot, so seed it once the app is drawn.
    void window.__HUB_PREVIEW__?.ready?.then(() => {
      window.setTimeout(() => beginSwitching(WORK_ACCOUNT_SLOT, "Work"), 500);
    });
  }
  // Previews only: open a person's profile directly, so a screenshot can show the profile's
  // Add friend actions without hunting for its author or member row.
  if (params.profile !== null && window.__HUB_PREVIEW__ !== undefined) {
    const profile = params.profile;
    const spaceId = params.profileSpace ?? undefined;
    void window.__HUB_PREVIEW__.ready.then(() => openPersonProfile(profile, spaceId));
  }
  // Previews only: start at the account recovery gate, and optionally pre-answer the source step.
  if (params.recovery !== null) {
    const test = (window as Window & { __HUB_TEST__?: { setRecovery(revision: number, status: unknown): void } }).__HUB_TEST__;
    test?.setRecovery(999, {
      phase: params.recovery,
      reason: params.recovery === "incomplete" ? "history_not_found" : null,
      retrying: params.recovery === "incomplete",
      startEmpty: params.recoverySource === "empty",
      binding: { accountId: previewIds.localAccountId, localDeviceId: previewIds.localDeviceId,
        localDeviceGeneration: 1, sessionId: "1", networkGeneration: "1", attemptGeneration: "1" },
    });
    if (params.recoverySource !== null) setRecoverySource(previewIds.localAccountId, params.recoverySource);
  }

  const route = params.route ?? entry.route ?? defaultRoute ?? null;
  if (route !== null && route !== productRoutePaths.home) {
    openRouteOnActivation(route);
  }

  const scenarioSteps = params.run === null ? entry.steps : entry.runs?.[params.run];
  if (window.__HUB_PREVIEW__ && params.run !== "none" && scenarioSteps?.length) {
    window.__HUB_PREVIEW__.scenarioReady = runCatalogueSteps(entry, params.run);
  }
  return true;
}
