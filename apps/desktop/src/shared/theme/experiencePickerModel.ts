// The experience picker model (design-system 10.12.3.1, normative). Pure: it
// maps picker inputs to the `{ selection, schemePreference }` pair the
// appearance document stores, derives what the picker shows, and models the
// timing rules (debounce, card accent, newest-wins queue, rollback, Windows
// scheme flips) as reducers the runtime follows. Every row of the
// normative tables is a case in `experiencePickerModel.test.ts`.

import type {
  LookSelection,
  PickerChoice,
  SchemePreference,
} from "../../state/appearance/appearanceSchema";
import {
  EXPERIENCE_IDS,
  LOOKS,
  isTwoScheme,
  lookFor,
  type ExperienceId,
  type LookId,
} from "./experiences";

export type { PickerChoice } from "../../state/appearance/appearanceSchema";

export type PickerInput =
  | { kind: "card"; experience: ExperienceId }
  /** Light, Dark or Match Windows. */
  | { kind: "scheme"; scheme: SchemePreference }
  /** Settings only. */
  | { kind: "dayNight"; on: boolean }
  | { kind: "dayLook"; look: LookId }
  | { kind: "nightLook"; look: LookId };

export type PickerVariant = "settings" | "onboarding";

export interface PickerSession {
  variant: PickerVariant;
  /**
   * Day and night was on at some time during this visit (Settings only), so a
   * pairing that happens to equal Match Windows never collapses the switch.
   */
  dayNightLatched: boolean;
}

export type DayNightTag = "day" | "night";

export type SchemeRow =
  /** A two-scheme experience: the segmented control with this value. */
  | { kind: "choice"; value: SchemePreference }
  /** A dark-only experience: the text "Always dark". */
  | { kind: "alwaysDark" }
  /** Day and night: the pairing line (Settings adds that it follows Windows). */
  | { kind: "pairing"; day: LookId; night: LookId };

export interface PickerView {
  /** The framed card: the experience of the fixed look, or of `day`. */
  framed: ExperienceId;
  /** Day and night is on (the switch in Settings, the pairing everywhere). */
  dayNight: boolean;
  /** "Day" and "Night" tags per card; both on one card when they share it. */
  tags: Readonly<Record<ExperienceId, readonly DayNightTag[]>>;
  schemeRow: SchemeRow;
  /** The look each card previews: the look a click on it would produce now. */
  previews: Readonly<Record<ExperienceId, LookId>>;
  /** The pairing for the By day and At night selects, while day and night is on. */
  pairing: { day: LookId; night: LookId } | null;
  /** The experience shown right now: the day or the night look by the OS's mode (#29). */
  active: ExperienceId;
}

/** The selected experience E: the experience of the fixed look, or of `day`. */
export function selectedExperience(selection: LookSelection): ExperienceId {
  return LOOKS[selection.kind === "fixed" ? selection.look : selection.day].experience;
}

/** Match Windows for a two-scheme experience: its own light look by day, dark look at night. */
export function matchWindows(experience: ExperienceId): LookSelection {
  return { kind: "auto", day: lookFor(experience, "light"), night: lookFor(experience, "dark") };
}

/** True when the selection is Match Windows for some experience. */
export function isMatchWindows(selection: LookSelection): boolean {
  if (selection.kind !== "auto") return false;
  const experience = LOOKS[selection.day].experience;
  return (
    isTwoScheme(experience) &&
    selection.day === lookFor(experience, "light") &&
    selection.night === lookFor(experience, "dark")
  );
}

/** Day and night is on: an `auto` pairing that is not Match Windows, or latched on this visit. */
export function isDayNight(selection: LookSelection, dayNightLatched: boolean): boolean {
  return dayNightLatched || (selection.kind === "auto" && !isMatchWindows(selection));
}

/**
 * The latch a visit starts with, and the one an external change re-syncs to:
 * on in Settings when the stored selection is already day and night.
 */
export function latchFor(variant: PickerVariant, choice: PickerChoice): boolean {
  return variant === "settings" && isDayNight(choice.selection, false);
}

function nightOf(selection: LookSelection): LookId {
  return selection.kind === "auto" ? selection.night : selection.look;
}

/** A card click by the "day and night off" rows. */
function cardOff(current: PickerChoice, experience: ExperienceId): PickerChoice {
  const preference = current.schemePreference;
  if (!isTwoScheme(experience)) {
    return { ...current, selection: { kind: "fixed", look: lookFor(experience, "dark") } };
  }
  if (preference === "system") return { ...current, selection: matchWindows(experience) };
  return { ...current, selection: { kind: "fixed", look: lookFor(experience, preference) } };
}

/**
 * The new choice after one picker input. Onboarding has no day-and-night
 * switch, so its inputs always use the "day and night off" rows.
 */
export function applyPickerInput(
  current: PickerChoice,
  input: PickerInput,
  variant: PickerVariant,
  dayNightLatched = false,
): PickerChoice {
  const selection = current.selection;
  const experience = selectedExperience(selection);
  const dayNight = variant === "settings" && isDayNight(selection, dayNightLatched);
  switch (input.kind) {
    case "card": {
      if (!dayNight) return cardOff(current, input.experience);
      return {
        ...current,
        selection: { kind: "auto", day: lookFor(input.experience, "light"), night: nightOf(selection) },
      };
    }
    case "scheme": {
      if (dayNight || !isTwoScheme(experience)) return current;
      if (input.scheme === "system") {
        return { selection: matchWindows(experience), schemePreference: "system" };
      }
      return {
        selection: { kind: "fixed", look: lookFor(experience, input.scheme) },
        schemePreference: input.scheme,
      };
    }
    case "dayNight": {
      if (variant !== "settings") return current;
      if (!input.on) return cardOff(current, experience);
      if (isTwoScheme(experience)) {
        return {
          ...current,
          selection: { kind: "auto", day: lookFor(experience, "light"), night: "night-dark" },
        };
      }
      return {
        ...current,
        selection: { kind: "auto", day: "sky-light", night: lookFor(experience, "dark") },
      };
    }
    case "dayLook":
    case "nightLook": {
      if (!dayNight) return current;
      const day = input.kind === "dayLook" ? input.look : selection.kind === "auto" ? selection.day : selection.look;
      const night = input.kind === "nightLook" ? input.look : nightOf(selection);
      return { ...current, selection: { kind: "auto", day, night } };
    }
  }
}

function perExperience<T>(value: (experience: ExperienceId) => T): Record<ExperienceId, T> {
  return Object.fromEntries(EXPERIENCE_IDS.map((id) => [id, value(id)])) as Record<ExperienceId, T>;
}

/** What the picker shows. The frame follows the stored selection, never the effective look. */
export function derivePickerView(
  current: PickerChoice,
  prefersDark: boolean,
  session: PickerSession,
): PickerView {
  const selection = current.selection;
  const framed = selectedExperience(selection);
  const pairingShown =
    session.variant === "settings"
      ? isDayNight(selection, session.dayNightLatched)
      : isDayNight(selection, false);
  const inputsUseDayNight = session.variant === "settings" && pairingShown;
  const day = selection.kind === "auto" ? selection.day : selection.look;
  const night = nightOf(selection);

  const tags = perExperience<DayNightTag[]>(() => []);
  if (pairingShown) {
    tags[framed].push("day");
    tags[LOOKS[night].experience].push("night");
  }

  let schemeRow: SchemeRow;
  if (pairingShown) schemeRow = { kind: "pairing", day, night };
  else if (!isTwoScheme(framed)) schemeRow = { kind: "alwaysDark" };
  else if (selection.kind === "fixed") schemeRow = { kind: "choice", value: LOOKS[selection.look].scheme };
  else schemeRow = { kind: "choice", value: "system" };

  const previews = perExperience((experience) => {
    if (inputsUseDayNight) return lookFor(experience, "light");
    if (!isTwoScheme(experience)) return lookFor(experience, "dark");
    const preference = current.schemePreference;
    if (preference === "system") return lookFor(experience, prefersDark ? "dark" : "light");
    return lookFor(experience, preference);
  });

  return {
    framed,
    dayNight: pairingShown,
    tags,
    schemeRow,
    previews,
    pairing: pairingShown ? { day, night } : null,
    active: LOOKS[selection.kind === "fixed" ? selection.look : prefersDark ? selection.night : selection.day].experience,
  };
}

// ---------------------------------------------------------------------------
// Timing (design-system 10.12.3.1, rules 1 to 7). Logic timers, not
// animation durations: the switch's own motion lives in experienceSwitch.ts.

/** Card inputs (arrowing across cards) are debounced; other inputs apply at once. */
export const CARD_DEBOUNCE_MS = 150;
/** The pack's switch accent plays inside the selected card for this long. */
export const CARD_ACCENT_MS = 180;
/** Past this much preparation the switch happens without its flourish. */
export const PREPARE_LIMIT_MS = 1_500;
/** Pointer or keyboard input for rule 6; moving the pointer counts. */
export const OS_FLIP_INPUT_EVENTS = ["pointerdown", "pointermove", "keydown", "wheel"] as const;
/** A Windows flip that changes the experience waits for this much input silence. */
export const OS_FLIP_IDLE_MS = 10_000;
/** A reported Windows mode applies only once it has held this long (a bounce never lands). */
export const OS_FLIP_SETTLE_MS = 10_000;
/** An automatic flip is never undone by the next one sooner than this. */
export const OS_FLIP_MIN_DWELL_MS = 15 * 60_000;
/** Palette commands start after the palette's exit. */
export const PALETTE_EXIT_MS = 140;

/**
 * When the whole-app switch for a card may start: after the debounce of the
 * last card input and after the card's own accent, so the two never overlap.
 */
export function cardSwitchStartAt(lastCardInputAt: number, accentStartedAt: number): number {
  return Math.max(lastCardInputAt + CARD_DEBOUNCE_MS, accentStartedAt + CARD_ACCENT_MS);
}

/** A late card accent (a slow kit load) never holds the switch longer than this. */
export const CARD_ACCENT_WAIT_MS = 100;

/**
 * When the whole-app switch for a card starts, given when its accent really
 * started (null: nothing plays, no accent services yet or reduced motion).
 * Without an accent it starts at the debounce end; a late accent never holds
 * it more than 100 ms past that.
 */
export function cardSwitchAt(lastCardInputAt: number, accentStartedAt: number | null): number {
  const withoutAccent = lastCardInputAt + CARD_DEBOUNCE_MS;
  if (accentStartedAt === null) return withoutAccent;
  return Math.min(cardSwitchStartAt(lastCardInputAt, accentStartedAt), withoutAccent + CARD_ACCENT_WAIT_MS);
}

/** What the queue needs to know about a request. */
export interface SwitchQueueRequest {
  /** The look the request would put on screen now. */
  readonly look: LookId;
  /** A committing request is never cancelled by leaving the picker (D1). */
  readonly commit: boolean;
}

export interface SwitchQueueState<R> {
  running: R | null;
  pending: R | null;
}

export type SwitchQueueEvent<R> =
  | { type: "request"; request: R }
  | { type: "settled" }
  /** Leaving the picker with an uncommitted preview (rule 5), or a rollback. */
  | { type: "leave" };

export interface SwitchQueueStep<R> {
  state: SwitchQueueState<R>;
  /** Start this request's transition now. */
  start: R | null;
  /** Apply this request without a transition (its look is already on screen). */
  instant: R | null;
  /** Requests to cancel: a cancelled running request settles without applying. */
  cancel: R[];
  /** A pending request replaced by a newer one. */
  dropped: R | null;
}

function step<R>(
  state: SwitchQueueState<R>,
  changes: Partial<Omit<SwitchQueueStep<R>, "state">> = {},
): SwitchQueueStep<R> {
  return { state, start: null, instant: null, cancel: [], dropped: null, ...changes };
}

/**
 * The switch queue (rule 3): while a switch runs only the newest request is
 * kept and starts after Settle; a request whose look is already the
 * effective look plays no transition. Leaving (rule 5) cancels every request
 * that does not commit: the running one stays in its slot until it settles,
 * without applying.
 */
export function reduceSwitchQueue<R extends SwitchQueueRequest>(
  state: SwitchQueueState<R>,
  event: SwitchQueueEvent<R>,
  effectiveLook: LookId,
): SwitchQueueStep<R> {
  switch (event.type) {
    case "request": {
      if (state.running !== null) {
        return step({ running: state.running, pending: event.request }, { dropped: state.pending });
      }
      if (event.request.look === effectiveLook) {
        return step(state, { instant: event.request });
      }
      return step({ running: event.request, pending: null }, { start: event.request });
    }
    case "settled": {
      const next = state.pending;
      if (next === null) return step<R>({ running: null, pending: null });
      if (next.look === effectiveLook) return step<R>({ running: null, pending: null }, { instant: next });
      return step({ running: next, pending: null }, { start: next });
    }
    case "leave": {
      const cancel = [state.running, state.pending].filter(
        (request): request is R => request !== null && !request.commit,
      );
      const pending = state.pending !== null && state.pending.commit ? state.pending : null;
      return step({ running: state.running, pending }, { cancel });
    }
  }
}

export interface OsFlipContext {
  /** The window is hidden or minimised. */
  hidden: boolean;
  modalOpen: boolean;
  /** A Space portal or an experience switch is running. */
  transitionRunning: boolean;
  /** The flip changes the experience (and so the geometry), not only the scheme. */
  changesExperience: boolean;
  now: number;
  lastInputAt: number;
  /** When Windows last reported the mode this flip goes to. */
  reportedAt: number;
  /** The last automatic flip, and whether this one would undo it; null before the first. */
  lastFlip: { at: number; reverts: boolean } | null;
}

export type OsFlipDecision =
  | { kind: "instant" }
  | { kind: "switch" }
  | { kind: "waitForGates" }
  | { kind: "waitForIdle"; ms: number }
  | { kind: "hold"; ms: number };

/**
 * A Windows light or dark change under an `auto` selection (rule 6), with
 * hysteresis: the reported mode applies only once it has held for 10 s, and
 * an automatic flip is undone no sooner than 15 min after it, so a mode that
 * flaps never flips the look back and forth. Then: at once while hidden;
 * otherwise after modals close and transitions settle, and, when the
 * experience changes, after 10 s without pointer or keyboard input.
 */
export function decideOsFlip(context: OsFlipContext): OsFlipDecision {
  const settle = context.reportedAt + OS_FLIP_SETTLE_MS - context.now;
  const dwell =
    context.lastFlip !== null && context.lastFlip.reverts
      ? context.lastFlip.at + OS_FLIP_MIN_DWELL_MS - context.now
      : 0;
  const hold = Math.max(settle, dwell);
  if (hold > 0) return { kind: "hold", ms: hold };
  if (context.hidden) return { kind: "instant" };
  if (context.modalOpen || context.transitionRunning) return { kind: "waitForGates" };
  if (context.changesExperience) {
    const quiet = context.now - context.lastInputAt;
    if (quiet < OS_FLIP_IDLE_MS) return { kind: "waitForIdle", ms: OS_FLIP_IDLE_MS - quiet };
  }
  return { kind: "switch" };
}
