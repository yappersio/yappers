// Pure parser for the preview URL contract (hub-rebuild-plan.md 6.3): every
// `?param=` capture.mjs, motion.mjs or a manual browser tab may pass. Kept
// side-effect free (no `window`, nothing beyond the search string in) so it
// is exhaustively unit tested; `previewBackend.ts` is the only caller that
// touches the page with what this returns.

import { isLocale, type Locale } from "../i18n/locale";

const LOOK_ID_PATTERN = /^[a-z0-9][a-z0-9-]{0,39}$/u;
const MAX_DELAY_MS = 600_000;

export type PreviewLocale = Locale;

export interface PreviewUrlParams {
  /** A committed world name or a scenario-catalogue id; resolving it is `index.mjs`'s job, not this parser's. */
  readonly scenario: string | null;
  readonly route: string | null;
  /** From `look=`, falling back to the `theme=` alias. */
  readonly look: string | null;
  readonly locale: PreviewLocale | null;
  /** Every read's artificial wait, in ms; `null` keeps the scenario's own default. */
  readonly delayMs: number | null;
  /** `clock=live` keeps the real clock instead of anchoring it at the fixtures' base time. */
  readonly liveClock: boolean;
  /** A scenario's named step list (`scenarios/*.mjs`'s `runs`); `"none"` runs no steps. */
  readonly run: string | null;
  /** Pauses every animation at its start frame once the steps (if any) finish. */
  readonly freeze: boolean;
  /** A portal frame fraction in `[0, 1]`, only meaningful together with `freeze`. */
  readonly p: number | null;
  /** `quality=full` pins ambient "on" and material "glass", ignoring the graphics safety check (design-system 2.11): a fidelity or motion run's own screen must not depend on whether this launch's Chromium happens to auto-tune down. */
  readonly fullQuality: boolean;
  /** `chatMode=lite|spaces` answers the phone shell's first-run mode question, as onboarding would. */
  readonly chatMode: "lite" | "spaces" | null;
  /** `relayLabels=off` commits Relay's icon-only header row (Settings > Appearance). */
  readonly relayLabelsOff: boolean;
  /** `recovery=<phase>` starts the app at the account recovery gate in that restore phase. */
  readonly recovery: "pending" | "fetching_history" | "incomplete" | null;
  /** `recoverySource=<source>` pre-answers the source step for the gate's file/ask paths. */
  readonly recoverySource: "device" | "friend" | "file" | "empty" | null;
  /** `profile=<accountId>` opens that person's profile once the account is ready (a screenshot seed). */
  readonly profile: string | null;
  /** `profileSpace=<spaceId>` is the Space the seeded profile shows its Add friend from. */
  readonly profileSpace: string | null;
}

function parseDelay(value: string | null): number | null {
  if (value === null || !/^\d+$/u.test(value)) return null;
  return Math.min(Number(value), MAX_DELAY_MS);
}

function parseLook(value: string | null): string | null {
  return value !== null && LOOK_ID_PATTERN.test(value) ? value : null;
}

function parseLocale(value: string | null): PreviewLocale | null {
  return value !== null && isLocale(value) ? value : null;
}

function parseFraction(value: string | null): number | null {
  if (value === null) return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed >= 0 && parsed <= 1 ? parsed : null;
}

/** `search` is `window.location.search` or an equivalent query string; a leading `?` is optional. */
export function parsePreviewUrl(search: string): PreviewUrlParams {
  const params = new URLSearchParams(search);
  const route = params.get("route");
  return {
    scenario: params.get("scenario"),
    route: route !== null && route.startsWith("/") ? route : null,
    look: parseLook(params.get("look")) ?? parseLook(params.get("theme")),
    locale: parseLocale(params.get("locale")),
    delayMs: parseDelay(params.get("delay")),
    liveClock: params.get("clock") === "live",
    run: params.get("run"),
    freeze: params.get("freeze") === "1",
    p: parseFraction(params.get("p")),
    fullQuality: params.get("quality") === "full",
    chatMode: params.get("chatMode") === "lite" ? "lite" : params.get("chatMode") === "spaces" ? "spaces" : null,
    relayLabelsOff: params.get("relayLabels") === "off",
    recovery: params.get("recovery") === "pending" || params.get("recovery") === "fetching_history" ||
      params.get("recovery") === "incomplete" ? params.get("recovery") as "pending" | "fetching_history" | "incomplete" : null,
    recoverySource: params.get("recoverySource") === "device" || params.get("recoverySource") === "friend" ||
      params.get("recoverySource") === "file" || params.get("recoverySource") === "empty"
      ? params.get("recoverySource") as "device" | "friend" | "file" | "empty" : null,
    profile: params.get("profile"),
    profileSpace: params.get("profileSpace"),
  };
}
