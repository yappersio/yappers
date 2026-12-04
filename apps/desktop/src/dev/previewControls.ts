import { seedInboxPreview } from "./previewInboxSeed";
import { refreshGroups } from "../features/groups/groupData";
// Extends the mocked backend's `window.__HUB_PREVIEW__` (`scenario` and
// `backend`, set by `installPreviewBackend` in e2e/preview/install-preview.mjs)
// with what a live preview tab adds on top: a readiness signal, translated
// lookups so scenario steps address elements by catalog key rather than raw
// English text, a step runner, an animation freeze/thaw pair, a look switch
// and direct navigation -- the surface capture.mjs and motion.mjs drive.

import { openIntentCoordinator } from "../app/open-intents/OpenIntentCoordinator";
import { parseOpenIntent } from "../app/open-intents/parseOpenIntent";
import { enCatalog } from "../i18n/catalogs/en";
import { trCatalog } from "../i18n/catalogs/tr";
import { deCatalog } from "../i18n/catalogs/de";
import { esCatalog } from "../i18n/catalogs/es";
import { frCatalog } from "../i18n/catalogs/fr";
import { ptBrCatalog } from "../i18n/catalogs/pt-BR";
import type { Locale } from "../i18n/locale";
import { readLocalePreference, resolveLocalePreference } from "../i18n/localePreference";
import type { MessageCatalog } from "../i18n/types";
import { productRouter } from "../app/router/router";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { loadOlderScopedChannelMessages, loadScopedChannelMessages } from "../features/scopedSpaces/scopedChannelMessagesQuery";
import { artworkSources } from "../shared/ui/art/artworkDecoder";
import { productLocationState, readProductLocationAccount } from "../app/router/routeDescriptors";
import { skyTextureKey, type SkyTextureKind } from "../shared/experiences/sky/portal/layers";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { toast } from "../shared/ui/overlay/toast";
import { LOOKS } from "../shared/theme/experiences";
import type { PortalKind } from "../shared/theme/themePack";
import { textures } from "../shared/ui/portal/textureCache";
import { switchPreviewLook } from "./previewLook";
import { previewIds } from "../../e2e/preview/index.mjs";
import type {
  PairingBackend,
  PreviewScenarioName,
  ScopedPreviewBackend,
  SyncStatusPreviewBackend,
} from "../../e2e/preview/index.mjs";
import type { AppLockBackend } from "../../e2e/preview/app-lock-backend.mjs";
import type { DeadhandBackend } from "../../e2e/preview/deadhand-backend.mjs";

/**
 * One scenario step: a click or key press addressed by ARIA role and an
 * i18n catalog key (resolved through `t`, so the same step list runs in
 * either locale), a click on what a fixture names (a person's name reads the
 * same in every locale), a plain wait, or arming the portal engine's own freeze
 * (`window.__HUB_PORTAL__.freeze`, frameLogger.ts) ahead of a travel step.
 * `scenarios/*.mjs`'s `steps` and `runs` are built from these. A "key" step's
 * modifiers default to off, so `{ kind: "key", key: "2", ctrl: true }` is the
 * shell's own Ctrl+2 "jump to Space 2" shortcut (ShellFrame.tsx), the only
 * deterministic way to reach the portal engine's "quick" variant
 * (portalStore.ts's `choosePortalVariant`, kind "space-quick"). A
 * "pairing-script" step picks the script the next pairing plays
 * (`PAIRING_SCRIPT_NAMES`), to reach a pairing state that needs no second device.
 */
export type PreviewStep =
  | { readonly kind: "seed-reporting";
      readonly view: "sheet" | "queue" | "review" | "submitted" | "profile" }
  | { readonly kind: "click" | "scroll"; readonly role: string; readonly nameKey: string }
  /** A click on what a fixture names (a person, a Space), optionally only a `data-scope`'s: the same in every locale. */
  | { readonly kind: "click-named"; readonly role: string; readonly name: string; readonly scope?: string }
  | {
      readonly kind: "key";
      readonly key: string;
      readonly ctrl?: boolean;
      readonly alt?: boolean;
      readonly shift?: boolean;
      readonly meta?: boolean;
    }
  | { readonly kind: "wait"; readonly ms: number }
  | { readonly kind: "wait-for" | "click-target" | "scroll-target" | "hover-target"; readonly selector: string }
  | { readonly kind: "fill"; readonly selector: string; readonly value: string }
  | { readonly kind: "context-menu"; readonly selector: string; readonly keyboard?: boolean }
  | { readonly kind: "assert-inbox"; readonly names: Readonly<Record<string, string>>;
      readonly readElsewhere?: boolean }
  | { readonly kind: "assert-call-layout" }
  | { readonly kind: "assert-call-roster"; readonly count: number }
  | { readonly kind: "navigate"; readonly route: string }
  /** An app deep link, through the app's own parser and open-intent coordinator. */
  | { readonly kind: "open-intent"; readonly url: string }
  | { readonly kind: "assert-call-media"; readonly cameras: number; readonly page?: number;
      readonly collapsed?: boolean; readonly dm?: boolean; readonly screen?: boolean }
  | { readonly kind: "seed-group-controls" }
  | { readonly kind: "seed-call-media"; readonly cameras: number; readonly roster?: number;
      readonly ptt?: boolean; readonly group?: boolean; readonly dm?: boolean;
      readonly joined?: boolean; readonly screen?: boolean; readonly screens?: number;
      readonly states?: readonly string[]; readonly screenState?: string;
      readonly names?: "stress" }
  | { readonly kind: "seed-inbox"; readonly variant: string }
  | { readonly kind: "resize-call-panel"; readonly width: number; readonly height: number }
  | { readonly kind: "ensure-context-open" }
  | { readonly kind: "ensure-context-closed" }
  | { readonly kind: "ensure-call-size"; readonly large: boolean }
  | { readonly kind: "scroll-inbox"; readonly fraction: number }
  | { readonly kind: "pairing-script"; readonly name: string }
  | { readonly kind: "portal-freeze"; readonly portalKind: PortalKind; readonly p: number };

export interface PreviewControls {
  readonly scenario: PreviewScenarioName;
  readonly backend: ScopedPreviewBackend;
  /** The joiner pairing mock (`e2e/preview/pairing-backend.mjs`); a scenario's steps pick its script before starting one. */
  readonly pairing?: PairingBackend;
  /** The app password and lock mock (`e2e/preview/app-lock-backend.mjs`, test round 1, T30). */
  readonly appLock?: AppLockBackend;
  /** The deadhand mock (`e2e/preview/deadhand-backend.mjs`, test round 1, T44): a press of the panic shortcut, a wipe. */
  readonly deadhand?: DeadhandBackend;
  /** The restore step's and clock notice's fakes (`e2e/preview/restore-backend.mjs`, #32/#34/#37). */
  readonly restore?: { set(kind: string): void };
  /** The sync status states (`e2e/preview/sync-status-backend.mjs`): idle, syncing, offline, uploading or in a call. */
  readonly syncStatus: SyncStatusPreviewBackend;
  /** Resolves once fonts are loaded, every present image has decoded, and a couple of frames have settled. */
  readonly ready: Promise<void>;
  /** The requested scenario has reached its final visible state. */
  scenarioReady?: Promise<void>;
  currentRoute(): string;
  /** A dotted path into the active locale's catalog (e.g. `"common.cancel"`); throws on a missing or non-string leaf. */
  t(key: string): string;
  run(steps: readonly PreviewStep[]): Promise<void>;
  /** Pauses every running animation at its current frame. */
  freeze(): void;
  /** Resumes animations `freeze()` paused. */
  thaw(): void;
  setLook(look: string): Promise<void>;
  /** The applied look id (the deep-link/theme id). */
  lookId(): string;
  /** The shared toast deck, for a motion check that needs one without a product action. */
  toast(title: string, tone?: "info" | "positive" | "warning" | "danger"): void;
  navigate(path: string): void;
  /** Production-build soak setup uses product queries, without importing source URLs. */
  loadSoakMessages(spaceId: string, channelId: string): Promise<number>;
  memoryInventory(): { production: boolean; mode: string; queryEntries: number;
    textureBytes: number; artworkEntries: number; artworkBytes: number };
  /**
   * Resolves once every Sky portal texture (`sky-veil`, `sky-rim`, `sky-rays`,
   * `sky-glow`) for the active look and device pixel ratio is resident in the
   * shared texture cache -- outside Sky, or once they already are, resolves
   * immediately. The explicit signal fidelity.mjs's `freezeAppPortal` waits
   * on for a portal capture's Prepare (round 5, item 3), in place of a
   * generic idle-callback heuristic that could report quiet between two of
   * Sky's own bake tiles before the whole job actually finished.
   */
  whenSkyTexturesBaked(): Promise<void>;
}

declare global {
  interface Window {
    __HUB_PREVIEW__?: PreviewControls;
  }
}

const catalogs: Record<Locale, MessageCatalog> = {
  en: enCatalog,
  tr: trCatalog,
  de: deCatalog,
  es: esCatalog,
  fr: frCatalog,
  "pt-BR": ptBrCatalog,
};

function activeLocale(): Locale {
  return resolveLocalePreference(readLocalePreference(), navigator.languages);
}

function t(key: string): string {
  const locale = activeLocale();
  let value: unknown = catalogs[locale];
  for (const segment of key.split(".")) {
    if (typeof value !== "object" || value === null) {
      value = undefined;
      break;
    }
    value = (value as Record<string, unknown>)[segment];
  }
  if (typeof value !== "string") {
    throw new Error(`previewControls.t: "${key}" is not a string in the ${locale} catalog`);
  }
  return value;
}

/** Elements an ARIA role resolves to, by tag when there is no explicit `role="..."`. */
const IMPLICIT_ROLE_SELECTORS: Record<string, string> = {
  heading: "h1, h2, h3, h4, h5, h6",
  region: "section[aria-label], section[aria-labelledby]",
  button: "button, [type=button], [type=submit]",
  link: "a[href]",
  listitem: "li",
  textbox: "input:not([type]), input[type=text], input[type=search], textarea",
  checkbox: "input[type=checkbox]",
  radio: "input[type=radio]",
  menuitem: "[role=menuitem]",
  tab: "[role=tab]",
};

function accessibleName(element: Element): string {
  const label = element.getAttribute("aria-label");
  if (label !== null && label.trim().length > 0) return label.trim();
  // A control named by other elements (a radio by its option's label).
  const labelledBy = element.getAttribute("aria-labelledby");
  if (labelledBy !== null) {
    const named = labelledBy
      .split(/\s+/u)
      .map((id) => document.getElementById(id)?.textContent?.trim() ?? "")
      .join(" ")
      .trim();
    if (named.length > 0) return named;
  }
  return (element.textContent ?? "").trim();
}

function findByRole(role: string, name: string, scope: string | null = null): HTMLElement | null {
  const selector = `[role="${role}"]${IMPLICIT_ROLE_SELECTORS[role] ? `, ${IMPLICIT_ROLE_SELECTORS[role]}` : ""}`;
  const candidates = Array.from(document.querySelectorAll<HTMLElement>(selector)).filter(
    (element) => scope === null || element.matches(`[data-scope="${scope}"]`),
  );
  const visible = candidates.filter((element) => !isHidden(element));
  const exact = visible.find((element) => accessibleName(element).includes(name));
  if (exact !== undefined) return exact;
  // A word that a sentence lowercases (a catalog's Turkish "watch" opens with a dotted capital I,
  // its button's label ends with it in lowercase): matched again ignoring case, by the locale's
  // own rules.
  const locale = activeLocale();
  const lowered = name.toLocaleLowerCase(locale);
  const nameOf = (element: HTMLElement) => accessibleName(element).toLocaleLowerCase(locale);
  return visible.find((element) => nameOf(element).includes(lowered)) ?? null;
}

function isHidden(element: HTMLElement): boolean {
  // `hidden` is `boolean | "until-found"`: any non-`false` value hides the element from this lookup.
  return (
    Boolean(element.hidden) ||
    element.getAttribute("aria-hidden") === "true" ||
    element.closest("[hidden]") !== null
  );
}

function assertNeverStep(step: never): never {
  throw new Error(`previewControls.run: unhandled step kind ${String((step as { kind: string }).kind)}`);
}

const FIND_RETRY_MS = 50;
const FIND_TIMEOUT_MS = 5_000;

/**
 * Retries `findByRole` for up to `FIND_TIMEOUT_MS`: `ready` (fonts, images,
 * a couple of frames) resolving is no guarantee that account-snapshot- or
 * query-dependent content -- exactly what most steps click -- has rendered
 * yet, so a single lookup right after `ready` is unreliable. Bounded, not a
 * busy loop: it gives up and the step fails loudly instead of hanging.
 */
async function waitForRole(role: string, name: string, scope: string | null = null): Promise<HTMLElement | null> {
  const deadline = performance.now() + FIND_TIMEOUT_MS;
  for (;;) {
    const found = findByRole(role, name, scope);
    if (found !== null) return found;
    if (performance.now() >= deadline) return null;
    await new Promise((resolve) => window.setTimeout(resolve, FIND_RETRY_MS));
  }
}

/** The control that owns the context column now: the title-bar toggle, or a Space room header's people icon where that bar slot is empty. */
function contextToggle(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-shell-part="context-toggle"]:not([data-hidden])')
    ?? document.querySelector<HTMLElement>('[data-scope="channel-header"][data-tool="members"] button');
}

async function runSteps(steps: readonly PreviewStep[]): Promise<void> {
  for (const step of steps) {
    switch (step.kind) {
      case "seed-reporting": await (await import("./previewReporting")).seedReportingPreview(step.view); break;
      case "scroll":
      case "click": {
        const name = t(step.nameKey);
        const target = await waitForRole(step.role, name);
        if (target === null) {
          throw new Error(
            `previewControls.run: no ${step.role} named "${name}" (key "${step.nameKey}") within ${FIND_TIMEOUT_MS}ms`,
          );
        }
        if (step.kind === "scroll") target.scrollIntoView({ block: "start" });
        else target.click();
        break;
      }
      case "click-named": {
        const target = await waitForRole(step.role, step.name, step.scope ?? null);
        if (target === null) {
          throw new Error(`previewControls.run: no ${step.role} named "${step.name}" within ${FIND_TIMEOUT_MS}ms`);
        }
        target.click();
        break;
      }
      case "key":
        document.activeElement?.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: step.key,
            ctrlKey: step.ctrl ?? false,
            altKey: step.alt ?? false,
            shiftKey: step.shift ?? false,
            metaKey: step.meta ?? false,
            bubbles: true,
            cancelable: true,
          }),
        );
        break;
      case "wait":
        await new Promise((resolve) => window.setTimeout(resolve, step.ms));
        break;
      case "context-menu":
        document.querySelector(step.selector)?.dispatchEvent(new MouseEvent("contextmenu", {
          bubbles: true, cancelable: true,
        }));
        break;
      case "assert-inbox": break; // Browser assertions are owned by capture.mjs.
      case "seed-inbox": await seedInboxPreview(step.variant); break;
      case "resize-call-panel": {
        const panel = document.querySelector<HTMLElement>(".workspace-call-panel");
        if (panel !== null) {
          panel.style.width = `${step.width}px`;
          panel.style.height = `${step.height}px`;
        }
        break;
      }
      // Capture support: a second side column is the pack's (Members, the voice session, or the
      // shell's Network), so open whichever this route offers before pressing it for room.
      case "ensure-context-open": {
        const context = document.querySelector<HTMLElement>(
          '[data-scope="shell"][data-part="context"]');
        if ((context?.getBoundingClientRect().width ?? 0) < 1) {
          contextToggle()?.click();
        }
        break;
      }
      case "ensure-context-closed": {
        const context = document.querySelector<HTMLElement>(
          '[data-scope="shell"][data-part="context"]');
        if ((context?.getBoundingClientRect().width ?? 0) > 0) {
          contextToggle()?.click();
        }
        break;
      }
      // The call's size key: Enlarge gives the call the whole place, Shrink (or a phone's Back)
      // returns it to the strip over the chat.
      case "ensure-call-size": {
        const expansion = document.querySelector<HTMLElement>("[data-call-expansion]");
        if ((expansion?.dataset.size === "large") === step.large) break;
        document.querySelector<HTMLElement>(
          '[data-call-part="size"], [data-call-part="back"]')?.click();
        break;
      }
      case "scroll-inbox": { const scroll = document.querySelector<HTMLElement>(".inbox-scroll"); if (scroll) scroll.scrollTop = scroll.scrollHeight * step.fraction; break; }
      case "assert-call-layout": {
        const strip = document.querySelector<HTMLElement>('[data-call-strip]');
        const mobile = document.querySelector('[data-platform="mobile"]') !== null;
        const panels = document.querySelectorAll('.hub-scope-voice-panel.hub-part-controls');
        if (strip && !mobile) {
          if (strip.querySelector('.call-strip-actions') || panels.length !== 1) {
            throw new Error("Desktop call actions must have one panel owner");
          }
          const panel = panels[0].getBoundingClientRect();
          const buttons = [...panels[0].querySelectorAll(':scope > button')]
            .map(button => button.getBoundingClientRect());
          if (buttons.some(button => Math.abs(button.top - buttons[0].top) > 1 ||
            Math.abs(button.height - buttons[0].height) > 1 ||
            button.left < panel.left - 1 || button.right > panel.right + 1)) {
            throw new Error("Call panel actions must align in one bounded row");
          }
        }
        if (strip && mobile && strip.querySelectorAll('.call-strip-actions').length !== 1) {
          throw new Error("Phone call strip must keep its quick actions");
        }
        if (strip) {
          const controls = [...strip.querySelectorAll<HTMLElement>('.call-strip-actions button')]
            .filter(button => button.getClientRects().length > 0)
            .map(button => button.getBoundingClientRect());
          if (mobile && controls.some(r => r.width < 47.5 || r.height < 47.5)) {
            throw new Error("Call quick action below 48px");
          }
          if (controls.some((a, i) => controls.slice(i + 1).some(b =>
            Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 &&
            Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1))) {
            throw new Error("Call controls overlap");
          }
          for (const button of strip.querySelectorAll<HTMLElement>(
            '.call-strip-actions button:not([aria-disabled="true"]), ' +
            '.call-strip-auxiliary button:not([aria-disabled="true"]), ' +
            '.mobile-voice-ptt:not(:disabled)')) {
            if (button.getClientRects().length === 0) continue;
            const rect = button.getBoundingClientRect();
            const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.bottom - 2);
            if (!button.contains(hit)) {
              throw new Error("Call action is covered by another region");
            }
          }
          const header = document.querySelector<HTMLElement>(".mobile-header");
          const title = strip.querySelector<HTMLElement>(".call-strip-label");
          if (header && title && title.getClientRects().length > 0 &&
            getComputedStyle(header).overflow === "visible" &&
            [...header.querySelectorAll(".mobile-header-art svg")].some(art =>
              art.getBoundingClientRect().bottom > title.getBoundingClientRect().top + 1)) {
            throw new Error("Header artwork overlaps call strip title");
          }
          const composer = document.querySelector<HTMLElement>('[data-chat-surface] textarea');
          const gallery = document.querySelector<HTMLElement>(
            '[data-call-expansion][data-expanded="true"]');
          if (composer && gallery && composer.getClientRects().length > 0 &&
            gallery.getBoundingClientRect().bottom > composer.getBoundingClientRect().top + 1) {
            throw new Error("Call covers chat composer");
          }
        }
        const incoming = document.querySelector<HTMLElement>(".group-incoming-call");
        const header = document.querySelector<HTMLElement>(".mobile-header");
        if (incoming && header &&
          incoming.getBoundingClientRect().top < header.getBoundingClientRect().bottom) {
          throw new Error("Incoming group consent covers phone header");
        }
        // The grid takes its measured px sizes a frame or two after a seed, while the stage's
        // opening slide settles: the clip is judged on the settled stage, not on that first paint.
        const clipDeadline = performance.now() + 4_000;
        while (true) {
          const surface = document.querySelector<HTMLElement>(
            '[data-expanded="true"] .call-surface');
          let clipped: string | null = null;
          if (surface) {
            const bounds = surface.getBoundingClientRect();
            const scrolling = surface.hasAttribute("data-grid-scroll") ||
              surface.querySelector('[data-voice-strip="scroll"]') !== null;
            const focused = surface.hasAttribute("data-focus");
            const tiles = surface.querySelectorAll<HTMLElement>(scrolling || focused
              ? '.call-media-pager' : '.call-grid > .call-tile, .call-media-pager');
            for (const tile of tiles) {
              const rect = tile.getBoundingClientRect();
              if (rect.bottom > bounds.bottom + 1 || rect.right > bounds.right + 1) {
                clipped = `Camera tile or pager clipped: ${tile.className} bottom ` +
                  `${Math.round(rect.bottom)}/${Math.round(bounds.bottom)} right ` +
                  `${Math.round(rect.right)}/${Math.round(bounds.right)}`;
                break;
              }
            }
          }
          if (clipped === null) break;
          if (performance.now() >= clipDeadline) throw new Error(clipped);
          await new Promise(resolve => window.setTimeout(resolve, 100));
        }
        // The call's size: a strip keeps the chat's composer under it, the large stage hides the
        // chat, and the size key names itself with a tooltip.
        const expansion = document.querySelector<HTMLElement>(
          '[data-call-expansion][data-expanded="true"]');
        if (expansion !== null && !expansion.closest(".workspace-call-panel")) {
          const sizeKey = document.querySelector<HTMLElement>('[data-call-part="size"]');
          const large = expansion.dataset.size === "large";
          if (sizeKey !== null && ((sizeKey.getAttribute("aria-label") ?? "") === "" ||
            !sizeKey.hasAttribute("data-tooltip"))) {
            throw new Error("Call size key must name itself and offer a tooltip");
          }
          const chat = [...document.querySelectorAll<HTMLElement>(
            ".call-chat-layout > .call-chat, .group-chat-stage > [data-scope='space-channel']," +
            " .hub-scope-messages-surface > .hub-scope-messages-conversation")]
            .find(node => node.parentElement === expansion.parentElement);
          if (chat !== undefined) {
            const shown = chat.getClientRects().length > 0;
            if (shown === large) {
              throw new Error(large ? "The large call stage leaves the chat showing"
                : "The call strip hides its chat");
            }
            if (shown) {
              const call = expansion.getBoundingClientRect(), below = chat.getBoundingClientRect();
              if (below.top < call.bottom - 1) throw new Error("Call strip covers its chat");
              if (Math.abs(below.width - call.width) > 1) {
                throw new Error("The chat under a call strip is not full width");
              }
            }
          }
        }
        break;
      }
      case "assert-call-roster": {
        const deadline = performance.now() + 15_000;
        while (true) {
          const count = document.querySelectorAll(
            "[data-call-tile], [data-call-roster] > li, [data-call-rows] > li").length;
          if (count === step.count) break;
          if (performance.now() >= deadline) {
            throw new Error(`Roster ${count}, expected ${step.count}`);
          }
          await new Promise(resolve => window.setTimeout(resolve, 50));
        }
        break;
      }
      case "navigate": navigate(step.route); break;
      case "open-intent": {
        const parsed = parseOpenIntent(step.url);
        if (!parsed.ok) throw new Error(`previewControls.run: open intent ${parsed.error}`);
        openIntentCoordinator.accept(parsed.intent);
        break;
      }
      case "assert-call-media": {
        const phone = document.querySelector('[data-platform="mobile"]') !== null;
        const cap = step.dm ? 1 : phone ? 4 : 16;
        const expected = step.collapsed ? 0
          : Math.min(cap, Math.max(0, step.cameras - (step.page ?? 0) * cap));
        const deadline = performance.now() + 15_000;
        while (true) {
          const playing = document.querySelectorAll(
            '.call-surface .call-tile[data-kind="camera"][data-state="live"]').length;
          const watches = window.__HUB_PREVIEW__!.backend.screenShare.watchCount();
          if (playing === expected && watches === expected + (step.screen ? 1 : 0)) break;
          if (performance.now() >= deadline) {
            throw new Error(`Camera bound: ${playing} pictures / ${watches} watches, ` +
              `expected ${expected}`);
          }
          await new Promise(resolve => window.setTimeout(resolve, 50));
        }
        break;
      }
      case "seed-call-media": {
        const backend = window.__HUB_PREVIEW__!.backend;
        let groupId: string | undefined;
        if (step.group) {
          const created = await backend.invoke("scoped_create_group",
            { name: "Weekend friends", members: [] }) as { group: { groupId: string } };
          groupId = created.group.groupId;
          if (step.joined === false) backend.groups.ring(groupId);
        }
        const seeded = await backend.invoke("preview_call_media", { cameras: step.cameras,
          groupId, joined: step.joined, dm: step.dm, roster: step.roster, ptt: step.ptt,
          screen: step.screen, screens: step.screens, states: step.states,
          screenState: step.screenState, names: step.names,
        }) as { route: string };
        refreshGroups(); navigate(seeded.route);
        break;
      }
      case "seed-group-controls": {
        const created = await window.__HUB_PREVIEW__!.backend.invoke("scoped_create_group", { name: "Preview group", members: [] }) as { group: { groupId: string } };
        refreshGroups();
        navigate(`/messages/groups/${created.group.groupId}`);
        break;
      }
      case "wait-for":
      case "click-target":
      case "scroll-target":
      case "hover-target": {
        const deadline = performance.now() + 15_000;
        while (!document.querySelector(step.selector)) {
          if (performance.now() >= deadline) throw new Error(`Preview state missing: ${step.selector}`);
          await new Promise(resolve => window.setTimeout(resolve, 50));
        }
        if (step.kind === "click-target") document.querySelector<HTMLElement>(step.selector)?.click();
        if (step.kind === "scroll-target") document.querySelector<HTMLElement>(step.selector)?.scrollIntoView({ block: "center" });
        break;
      }
      case "fill": {
        const target = document.querySelector<HTMLInputElement | HTMLTextAreaElement>(step.selector);
        if (target !== null) {
          // React reads the native setter's value; a plain assignment would be skipped as unchanged.
          const prototype = target instanceof HTMLTextAreaElement
            ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          Object.getOwnPropertyDescriptor(prototype, "value")?.set?.call(target, step.value);
          target.dispatchEvent(new Event("input", { bubbles: true }));
        }
        break;
      }
      case "pairing-script":
        window.__HUB_PREVIEW__?.pairing?.setNextPairingScript(step.name);
        break;
      case "portal-freeze":
        window.__HUB_PORTAL__?.freeze(step.portalKind, step.p);
        break;
      default:
        assertNeverStep(step);
    }
    // One frame between steps, so React has committed before the next lookup.
    await new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));
  }
}

/** The four textures `sky/portal/layers.ts`'s Prepare bakes (`bakeSkyTexturesAtIdle`'s own list, order does not matter here). */
const SKY_TEXTURE_KINDS: readonly SkyTextureKind[] = ["sky-veil", "sky-rim", "sky-rays", "sky-glow"];

function whenSkyTexturesBaked(): Promise<void> {
  const effective = appliedAppearanceStore.getState().effective;
  if (LOOKS[effective.look].experience !== "sky") return Promise.resolve();
  const keys = SKY_TEXTURE_KINDS.map((kind) => skyTextureKey(kind, effective.look, effective.dpr));
  const allResident = () => keys.every((key) => textures.has(key));
  if (allResident()) return Promise.resolve();
  return new Promise((resolve) => {
    const unsubscribe = textures.subscribe(() => {
      if (!allResident()) return;
      unsubscribe();
      resolve();
    });
  });
}

function freeze(): void {
  for (const animation of document.getAnimations()) animation.pause();
}

function thaw(): void {
  for (const animation of document.getAnimations()) animation.play();
}

/**
 * The router's current location state carries the active account id
 * (`productLocationState`) only right after account activation; once
 * elsewhere (any in-app navigation that does not repeat it, exactly what a
 * bare `productRouter.navigate(path)` would do) it reads back `null`, and a
 * product route with no account in its state renders nothing. So this
 * always rebuilds a valid state instead of forwarding whatever is current,
 * falling back to the preview's own known local account id.
 *
 * Callers should `await window.__HUB_PREVIEW__.ready` first:
 * `ProductRouterGate` (app/shell/ShellGate.tsx) re-activates the account (and,
 * under `StrictMode`, briefly twice) while it settles in, and that
 * activation itself calls `productRouter.navigate("/home")`, which would
 * otherwise race a navigation made too early and win. `ready` waits out
 * that settling (`waitForRouterSettled` below) for exactly this reason.
 */
function navigate(path: string): void {
  const accountId = readProductLocationAccount(productRouter.state.location.state) ?? previewIds.localAccountId;
  void productRouter.navigate(path, { state: productLocationState(accountId) });
}

function waitForImagesDecoded(): Promise<void> {
  const images = Array.from(document.images);
  return Promise.all(
    images.map((image) =>
      image.complete ? Promise.resolve() : image.decode().catch(() => undefined),
    ),
  ).then(() => undefined);
}

function waitForSettledFrames(count: number): Promise<void> {
  return new Promise((resolve) => {
    let remaining = count;
    const step = () => {
      remaining -= 1;
      if (remaining <= 0) resolve();
      else requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

/** Waits for React's first commit into `#root`, so an image check right after sees what was actually rendered. */
function waitForMount(): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      const root = document.getElementById("root");
      // Before the app lock is known, the cover lives in its own root above the
      // app and #root stays empty by design (design-system 10.14, T30).
      const lockRoot = document.getElementById("hub-lock-root");
      if (((root !== null && root.firstElementChild !== null) ||
          (lockRoot !== null && lockRoot.firstElementChild !== null)) &&
        root?.querySelector("[data-appearance-loading]") === null) resolve();
      else requestAnimationFrame(check);
    };
    check();
  });
}

const ROUTER_SETTLE_QUIET_MS = 400;
const ROUTER_SETTLE_POLL_MS = 100;
const ROUTER_SETTLE_TIMEOUT_MS = 3_000;

/**
 * Waits for `productRouter`'s pathname to stop changing on its own: on
 * startup, `ProductRouterGate` (app/shell/ShellGate.tsx) activates the
 * account by navigating to `/home` itself, once and then -- `StrictMode`
 * double-invokes its mount effect -- once again a moment later, replacing
 * whatever route a caller already navigated to in between. Bounded, not a
 * busy loop: a one-shot startup settle wait, not a recurring poll.
 */
function waitForRouterSettled(): Promise<void> {
  return new Promise((resolve) => {
    const deadline = Date.now() + ROUTER_SETTLE_TIMEOUT_MS;
    let lastPathname = productRouter.state.location.pathname;
    let quietSince = Date.now();
    const check = () => {
      const pathname = productRouter.state.location.pathname;
      const now = Date.now();
      if (pathname !== lastPathname) {
        lastPathname = pathname;
        quietSince = now;
      }
      if (now - quietSince >= ROUTER_SETTLE_QUIET_MS || now >= deadline) {
        resolve();
        return;
      }
      window.setTimeout(check, ROUTER_SETTLE_POLL_MS);
    };
    check();
  });
}

function createReadySignal(): Promise<void> {
  return waitForMount()
    .then(() => Promise.all([document.fonts.ready, waitForImagesDecoded(), waitForSettledFrames(2)]))
    .then(() => waitForRouterSettled())
    .then(() => undefined);
}

/**
 * Installs the full preview control surface once `installPreviewBackend` has
 * set `scenario`, `backend` and (always) `pairing`, `appLock` and `deadhand` on
 * `window.__HUB_PREVIEW__`; this replaces that object, so it carries those
 * forward rather than dropping them.
 */
export function installPreviewControls(base: {
  scenario: PreviewScenarioName;
  backend: ScopedPreviewBackend;
}): void {
  const { pairing, appLock, deadhand, restore, syncStatus } = window.__HUB_PREVIEW__ ?? {};
  if (syncStatus === undefined) throw new Error("previewControls: the sync status mock is missing");
  window.__HUB_PREVIEW__ = {
    scenario: base.scenario,
    backend: base.backend,
    pairing,
    appLock,
    deadhand,
    restore,
    syncStatus,
    ready: createReadySignal(),
    currentRoute: () => productRouter.state.location.pathname,
    t,
    run: runSteps,
    freeze,
    thaw,
    setLook: switchPreviewLook,
    lookId: () => appliedAppearanceStore.getState().effective.look,
    toast: (title, tone = "info") => { toast.show({ tone, title, duration: 5_000 }); },
    navigate,
    async loadSoakMessages(spaceId, channelId) {
      const key = `messages:${spaceId}:${channelId}`;
      await loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId);
      for (let page = 0; page < 20; page++) {
        const entry = scopedSpaceQueryStore.getState().entries[key];
        if (entry?.kind !== "messages") throw new Error("Soak message query is missing");
        if (entry.nextCursor === null) return entry.messages.length;
        await loadOlderScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId);
      }
      throw new Error("Soak pagination exceeded its bound");
    },
    memoryInventory: () => ({ production: import.meta.env.PROD, mode: import.meta.env.MODE,
      queryEntries: Object.keys(scopedSpaceQueryStore.getState().entries).length,
      textureBytes: textures.bytes(), artworkEntries: artworkSources.size(),
      artworkBytes: artworkSources.bytes() }),
    whenSkyTexturesBaked,
  };
}
