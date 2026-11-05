// The token and picker gallery of the preview mode (implementation plan 6.3):
// `gallery-tokens` shows every colour token of the applied look, the type
// roles with the Turkish uppercase specimen (truncated and not), radii,
// shadows and focus rings; `gallery-picker` shows the picker in both
// variants, live, plus every model state of design-system 10.12.3.1 and a
// busy card; the wide Settings stage has Keep changes, which commits through
// the picker's handle (a failed write shows the save-failure toast). The
// capture harness shoots it once per look, so the page always shows the look
// on <html>. Development only: its headings are fixed English labels, not
// catalogue strings, and nothing ships to users.

import { StrictMode, useRef, type CSSProperties, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { useStore } from "zustand";

import skyLightTokens from "../../styles/tokens/looks/sky-light.css?raw";
import { I18nProvider, useI18n } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/types";
import type { PickerChoice } from "../../state/appearance/appearanceSchema";
import { HubMotionProvider } from "../ui/motion/HubMotionProvider";
import { LayerProvider } from "../ui/overlay/LayerProvider";
import { ToastHost } from "../ui/overlay/ToastHost";
import { HubButton } from "../ui/primitive/HubButton";
import { appliedAppearanceStore } from "./applyAppearance";
import { parseLookTokens } from "./contrastPairs";
import { ExperiencePicker, ExperiencePickerView, type ExperiencePickerHandle } from "./ExperiencePicker";
import { derivePickerView, type PickerVariant } from "./experiencePickerModel";
import type { ExperienceId } from "./experiences";

export type GalleryView = "tokens" | "picker";

/** The gallery view of a preview scenario id, or null for any other scenario. */
export function galleryViewForScenario(scenario: string): GalleryView | null {
  if (scenario === "gallery-tokens") return "tokens";
  if (scenario === "gallery-picker") return "picker";
  return null;
}

/** Every colour token name, in contract order (the look files share one order). */
const TOKEN_NAMES = Object.keys(parseLookTokens(skyLightTokens));

const TOKEN_GROUPS: ReadonlyArray<[string, RegExp]> = [
  ["Surfaces", /^(bg-window|surface-)/],
  ["Text", /^text-/],
  ["Lines", /^line-/],
  ["Accent and attention", /^(accent|attention)/],
  ["Actions", /^action-/],
  ["Status", /^(info|positive|warning|danger)/],
  ["Voice and presence", /^(voice-|presence-)/],
  ["Paths and ticks", /^(link-|tick-)/],
  ["Badges, rings and marks", /^(arrival|badge-|author|editing|focus-)/],
  ["Depth", /^(shadow-|glow-|rim)/],
  ["Controls", /^(field-|switch-|check-|slider-)/],
  ["Overlays and keys", /^(menu-|tooltip-|kbd-)/],
  ["Scroll, selection and matches", /^(scrollbar-|selection|match-|skeleton|caret)/],
];

const SHADOW_TOKEN = /^(shadow-|glow-|rim$|field-focus$)|^(?!switch-edge$).*-(edge|shadow)$/;

const ROLES = [
  "display",
  "page-title",
  "space-title",
  "channel-title",
  "panel-title",
  "dialog-title",
  "section-label",
  "nav-item",
  "body",
  "author",
  "row-title",
  "meta",
  "caption",
  "micro",
  "badge",
  "button",
  "kicker",
  "brand",
] as const;

/** The Turkish uppercase specimen of design-system 3.6. */
const SPECIMEN = "\u0130\u015e\u00c7\u011e\u00dc\u00d6 \u00e7al\u0131\u015fma \u015e\u0130\u015eL\u0130";

const page: CSSProperties = {
  display: "grid",
  gap: "var(--hub-space-8)",
  padding: "var(--hub-space-8)",
  minHeight: "100vh",
  overflowX: "auto",
  background: "var(--hub-surface-reading-solid)",
  color: "var(--hub-text-body)",
};

const panel: CSSProperties = {
  display: "grid",
  alignContent: "start",
  gap: "var(--hub-space-4)",
  padding: "var(--hub-space-6)",
  borderRadius: "var(--hub-radius-panel)",
  background: "var(--hub-surface-raised)",
  boxShadow: "var(--hub-shadow-panel)",
};

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section style={panel}>
      <h2 lang="en" data-type="panel-title" style={{ color: "var(--hub-text-primary)" }}>
        {title}
      </h2>
      {children}
    </section>
  );
}

function Swatch({ name }: { name: string }) {
  const token = `var(--hub-${name})`;
  const shadow = SHADOW_TOKEN.test(name);
  const chip: CSSProperties = shadow
    ? { background: "var(--hub-surface-raised)", boxShadow: token }
    : { background: token, boxShadow: "inset 0 0 0 1px var(--hub-line-subtle)" };
  return (
    <div style={{ display: "flex", alignItems: "center", gap: "var(--hub-space-2)", minWidth: 0 }}>
      <span style={{ flex: "none", width: 36, height: 24, borderRadius: "var(--hub-radius-xs)", ...chip }} />
      <span lang="en" data-type="micro" data-truncate="" style={{ color: "var(--hub-text-secondary)" }}>
        {name}
      </span>
    </div>
  );
}

function TokensView() {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const grouped = TOKEN_GROUPS.map(([title, pattern]) => ({
    title,
    names: TOKEN_NAMES.filter((name) => pattern.test(name)),
  }));
  return (
    <>
      <header lang="en" style={{ display: "grid", gap: "var(--hub-space-2)" }}>
        <span data-type="kicker" style={{ color: "var(--hub-accent-ink)" }}>
          gallery-tokens
        </span>
        <h1 data-type="page-title" style={{ color: "var(--hub-text-primary)" }}>
          {look}: color-scheme and {TOKEN_NAMES.length} colour tokens
        </h1>
      </header>

      <Section title="Colour tokens">
        <div style={{ display: "grid", gap: "var(--hub-space-5)" }}>
          {grouped.map((group) => (
            <div key={group.title} style={{ display: "grid", gap: "var(--hub-space-2)" }}>
              <span lang="en" data-type="section-label" style={{ color: "var(--hub-text-tertiary)" }}>
                {group.title}
              </span>
              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fill, minmax(236px, 1fr))",
                  gap: "var(--hub-space-2) var(--hub-space-4)",
                }}
              >
                {group.names.map((name) => (
                  <Swatch key={name} name={name} />
                ))}
              </div>
            </div>
          ))}
        </div>
      </Section>

      <Section title="Type roles">
        <div style={{ display: "grid", gap: "var(--hub-space-3)" }}>
          {ROLES.map((role) => (
            <div
              key={role}
              style={{
                display: "grid",
                gridTemplateColumns: "120px minmax(0, 1fr) 220px",
                alignItems: "center",
                gap: "var(--hub-space-4)",
              }}
            >
              <span lang="en" data-type="micro" style={{ color: "var(--hub-text-tertiary)" }}>
                {role}
              </span>
              <span data-type={role} lang="tr" style={{ color: "var(--hub-text-primary)" }}>
                {SPECIMEN}
              </span>
              <span
                data-type={role}
                data-truncate=""
                lang="tr"
                style={{ color: "var(--hub-text-primary)", boxShadow: "inset 0 0 0 1px var(--hub-line-subtle)" }}
              >
                {SPECIMEN}
              </span>
            </div>
          ))}
        </div>
      </Section>

      <Section title="Radii, depth and focus">
        <div lang="en" style={{ display: "grid", gap: "var(--hub-space-4)" }}>
        <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--hub-space-6)" }}>
          {["xs", "sm", "md", "lg", "xl", "panel", "stage", "control", "row", "pill"].map((radius) => (
            <div key={radius} style={{ display: "grid", gap: "var(--hub-space-2)", justifyItems: "center" }}>
              <span
                style={{
                  width: 64,
                  height: 44,
                  borderRadius: `var(--hub-radius-${radius})`,
                  background: "var(--hub-accent-soft)",
                  boxShadow: "inset 0 0 0 1px var(--hub-line-accent)",
                }}
              />
              <span data-type="micro" style={{ color: "var(--hub-text-tertiary)" }}>
                radius-{radius}
              </span>
            </div>
          ))}
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--hub-space-8)", padding: "var(--hub-space-4) 0" }}>
          {["raised", "panel", "float", "dialog"].map((depth) => (
            <div key={depth} style={{ display: "grid", gap: "var(--hub-space-2)", justifyItems: "center" }}>
              <span
                style={{
                  width: 120,
                  height: 72,
                  borderRadius: "var(--hub-radius-lg)",
                  background: "var(--hub-surface-overlay-solid)",
                  boxShadow: `var(--hub-shadow-${depth})`,
                }}
              />
              <span data-type="micro" style={{ color: "var(--hub-text-tertiary)" }}>
                shadow-{depth}
              </span>
            </div>
          ))}
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "var(--hub-space-8)" }}>
          <span
            data-type="button"
            style={{
              padding: "var(--hub-space-2) var(--hub-space-4)",
              borderRadius: "var(--hub-radius-control)",
              background: "var(--hub-action-secondary-bg)",
              color: "var(--hub-action-secondary-fg)",
              outline: "var(--hub-focus-width) var(--hub-focus-style) var(--hub-focus-ring)",
              outlineOffset: "var(--hub-focus-offset)",
            }}
          >
            Focus ring
          </span>
          <span
            data-type="button"
            style={{
              padding: "var(--hub-space-2) var(--hub-space-4)",
              borderRadius: "var(--hub-radius-control)",
              background: "var(--hub-field-bg)",
              color: "var(--hub-text-placeholder)",
              boxShadow: "var(--hub-field-focus)",
            }}
          >
            Field focus
          </span>
          <span
            data-hub-chrome=""
            style={{
              display: "inline-flex",
              padding: "var(--hub-space-3)",
              borderRadius: "var(--hub-radius-md)",
              background: "var(--hub-surface-chrome-solid)",
            }}
          >
            <span
              data-type="button"
              style={{
                padding: "var(--hub-space-1) var(--hub-space-3)",
                color: "var(--hub-text-on-chrome)",
                outline: "var(--hub-focus-width) var(--hub-focus-style) var(--hub-focus-ring)",
                outlineOffset: "var(--hub-focus-offset)",
              }}
            >
              Focus on chrome
            </span>
          </span>
        </div>
        </div>
      </Section>
    </>
  );
}

interface PickerState {
  title: string;
  variant: PickerVariant;
  choice: PickerChoice;
  latched?: boolean;
  busy?: ExperienceId;
}

/** Every display state of the picker model (design-system 10.12.3.1). */
const PICKER_STATES: readonly PickerState[] = [
  {
    title: "Onboarding: the D5 default (Day and Night tags, the pairing line)",
    variant: "onboarding",
    choice: { selection: { kind: "auto", day: "sky-light", night: "night-dark" }, schemePreference: "system" },
  },
  {
    title: "A fixed two-scheme look (Aperture, Light)",
    variant: "onboarding",
    choice: { selection: { kind: "fixed", look: "lens-light" }, schemePreference: "light" },
  },
  {
    title: "Match Windows (Pixel City)",
    variant: "onboarding",
    choice: { selection: { kind: "auto", day: "pixel-light", night: "pixel-dark" }, schemePreference: "system" },
  },
  {
    title: "A dark-only experience (Relay, Always dark)",
    variant: "onboarding",
    choice: { selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" },
  },
  {
    title: "A busy card (preparation past 300 ms)",
    variant: "onboarding",
    choice: { selection: { kind: "fixed", look: "horizon-dark" }, schemePreference: "dark" },
    busy: "horizon",
  },
  {
    title: "Settings: day and night on (Aperture by day, Relay at night)",
    variant: "settings",
    choice: { selection: { kind: "auto", day: "lens-light", night: "relay-dark" }, schemePreference: "light" },
  },
  {
    title: "Settings: both tags on one card (latched on a Match Windows pairing)",
    variant: "settings",
    choice: { selection: { kind: "auto", day: "sky-light", night: "sky-dark" }, schemePreference: "system" },
    latched: true,
  },
];

/** The live Settings picker on a stage wide enough for 3 x 2, and on a narrower one (2 x 3). */
const STAGES = [
  { title: "Settings (live, 1024 px stage: 3 x 2)", width: 1024, labelId: "gallery-picker-settings-wide", keep: true },
  { title: "Settings (live, 900 px stage: 2 x 3)", width: 900, labelId: "gallery-picker-settings-narrow", keep: false },
] as const;

/** A live Settings picker in a stage; the wide one commits with Keep changes, as P9's action bar does. */
function StagePicker({ stage }: { stage: (typeof STAGES)[number] }) {
  const { messages } = useI18n();
  const picker = useRef<ExperiencePickerHandle>(null);
  return (
    <div style={{ container: "hub-stage / inline-size", width: stage.width, maxWidth: "none" }}>
      <Section title={stage.title}>
        <span id={stage.labelId} data-type="section-label" style={{ color: "var(--hub-text-tertiary)" }}>
          {messages.appearance.experienceGroupLabel}
        </span>
        <ExperiencePicker ref={picker} variant="settings" labelledBy={stage.labelId} />
        {stage.keep ? (
          <div>
            <HubButton variant="primary" data-gallery-keep="" onClick={() => void picker.current?.commit()}>
              {messages.appearance.keepChanges}
            </HubButton>
          </div>
        ) : null}
      </Section>
    </div>
  );
}

function StaticPicker({ state, index }: { state: PickerState; index: number }) {
  const labelId = `gallery-picker-state-${index}`;
  const view = derivePickerView(state.choice, false, {
    variant: state.variant,
    dayNightLatched: state.latched ?? false,
  });
  return (
    <Section title={state.title}>
      <span id={labelId} lang="en" data-type="caption" style={{ color: "var(--hub-text-tertiary)" }}>
        {state.variant}
      </span>
      <div inert>
        <ExperiencePickerView
          variant={state.variant}
          labelledBy={labelId}
          view={view}
          busy={state.busy ?? null}
          onInput={() => undefined}
        />
      </div>
    </Section>
  );
}

function PickerView() {
  const { messages } = useI18n();
  return (
    <>
      <header lang="en" style={{ display: "grid", gap: "var(--hub-space-2)" }}>
        <span data-type="kicker" style={{ color: "var(--hub-accent-ink)" }}>
          gallery-picker
        </span>
        <h1 data-type="page-title" style={{ color: "var(--hub-text-primary)" }}>
          Experience picker
        </h1>
      </header>
      {STAGES.map((stage) => (
        <StagePicker key={stage.title} stage={stage} />
      ))}
      <div style={{ width: 672 }}>
        <Section title="Onboarding (live, 672 px card)">
          <span id="gallery-picker-onboarding" data-type="display" style={{ color: "var(--hub-text-primary)", fontSize: 40 }}>
            {messages.appearance.pickerTitle}
          </span>
          <ExperiencePicker variant="onboarding" labelledBy="gallery-picker-onboarding" />
        </Section>
      </div>
      <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(640px, 1fr))", alignItems: "start", gap: "var(--hub-space-8)" }}>
        {PICKER_STATES.map((state, index) => (
          <StaticPicker key={state.title} state={state} index={index} />
        ))}
      </div>
    </>
  );
}

export function TokenGallery({ view }: { view: GalleryView }) {
  return (
    <main data-scope="token-gallery" data-part="root" data-view={view} style={page}
      className="hub-has-scope hub-scope-token-gallery hub-has-part hub-part-root"
    >
      {view === "tokens" ? <TokensView /> : <PickerView />}
    </main>
  );
}

/**
 * Mounts the gallery with the app's language, appearance and layer providers
 * (the live region, the toast deck); the preview harness calls this.
 */
export function mountTokenGallery(container: HTMLElement, view: GalleryView, locale: Locale): void {
  document.documentElement.lang = locale;
  createRoot(container).render(
    <StrictMode>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <HubMotionProvider>
          <LayerProvider>
            <TokenGallery view={view} />
            <ToastHost />
          </LayerProvider>
        </HubMotionProvider>
      </I18nProvider>
    </StrictMode>,
  );
}
