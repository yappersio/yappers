import { describe, expect, it } from "vitest";

import { DEFAULT_APPEARANCE, type LookSelection, type PickerChoice } from "../../state/appearance/appearanceSchema";
import { resolveLook } from "../../state/appearance/resolveLook";
import { EXPERIENCE_IDS, type ExperienceId, type LookId } from "./experiences";
import {
  applyPickerInput,
  cardSwitchAt,
  cardSwitchStartAt,
  decideOsFlip,
  derivePickerView,
  isDayNight,
  isMatchWindows,
  latchFor,
  OS_FLIP_INPUT_EVENTS,
  OS_FLIP_MIN_DWELL_MS,
  OS_FLIP_SETTLE_MS,
  reduceSwitchQueue,
  type PickerInput,
  type PickerVariant,
  type SwitchQueueState,
} from "./experiencePickerModel";

const fixed = (look: LookId): LookSelection => ({ kind: "fixed", look });
const auto = (day: LookId, night: LookId): LookSelection => ({ kind: "auto", day, night });
const choice = (selection: LookSelection, schemePreference: PickerChoice["schemePreference"]): PickerChoice => ({
  selection,
  schemePreference,
});

/** The D5 first-run default: Open Sky by day, Night Transit at night, preference system. */
const D5 = choice(DEFAULT_APPEARANCE.selection, DEFAULT_APPEARANCE.schemePreference);

interface InputRow {
  row: string;
  from: PickerChoice;
  input: PickerInput;
  variant?: PickerVariant;
  latched?: boolean;
  to: PickerChoice;
}

// One case per row of the input table (design-system 10.12.3.1), plus the
// onboarding rule that inputs always use the "day and night off" rows.
const INPUT_ROWS: InputRow[] = [
  {
    row: "card E', off, two-scheme, preference light",
    from: choice(fixed("relay-dark"), "light"),
    input: { kind: "card", experience: "lens" },
    to: choice(fixed("lens-light"), "light"),
  },
  {
    row: "card E', off, two-scheme, preference dark",
    from: choice(fixed("sky-dark"), "dark"),
    input: { kind: "card", experience: "pixel" },
    to: choice(fixed("pixel-dark"), "dark"),
  },
  {
    row: "card E', off, two-scheme, preference system: Match Windows for E'",
    from: choice(auto("sky-light", "sky-dark"), "system"),
    input: { kind: "card", experience: "lens" },
    to: choice(auto("lens-light", "lens-dark"), "system"),
  },
  {
    row: "card E', off, dark-only: its dark look, preference remembered",
    from: choice(fixed("sky-light"), "light"),
    input: { kind: "card", experience: "relay" },
    to: choice(fixed("relay-dark"), "light"),
  },
  {
    row: "card E', off, dark-only from Match Windows",
    from: choice(auto("pixel-light", "pixel-dark"), "system"),
    input: { kind: "card", experience: "horizon" },
    to: choice(fixed("horizon-dark"), "system"),
  },
  {
    row: "the remembered preference returns on the next two-scheme card",
    from: choice(fixed("relay-dark"), "dark"),
    input: { kind: "card", experience: "sky" },
    to: choice(fixed("sky-dark"), "dark"),
  },
  {
    row: "card E', day and night on, two-scheme: its light look by day, night unchanged",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "card", experience: "pixel" },
    to: choice(auto("pixel-light", "night-dark"), "system"),
  },
  {
    row: "card E', day and night on, dark-only: its dark look by day",
    from: choice(auto("lens-light", "pixel-dark"), "light"),
    input: { kind: "card", experience: "relay" },
    to: choice(auto("relay-dark", "pixel-dark"), "light"),
  },
  {
    row: "card E', day and night latched on a Match Windows pairing",
    from: choice(auto("sky-light", "sky-dark"), "system"),
    input: { kind: "card", experience: "lens" },
    latched: true,
    to: choice(auto("lens-light", "sky-dark"), "system"),
  },
  {
    row: "scheme Light, two-scheme, off",
    from: choice(auto("lens-light", "lens-dark"), "system"),
    input: { kind: "scheme", scheme: "light" },
    to: choice(fixed("lens-light"), "light"),
  },
  {
    row: "scheme Dark, two-scheme, off",
    from: choice(fixed("sky-light"), "light"),
    input: { kind: "scheme", scheme: "dark" },
    to: choice(fixed("sky-dark"), "dark"),
  },
  {
    row: "scheme Match Windows, two-scheme, off",
    from: choice(fixed("pixel-dark"), "dark"),
    input: { kind: "scheme", scheme: "system" },
    to: choice(auto("pixel-light", "pixel-dark"), "system"),
  },
  {
    row: "scheme on a dark-only experience: not offered",
    from: choice(fixed("night-dark"), "light"),
    input: { kind: "scheme", scheme: "dark" },
    to: choice(fixed("night-dark"), "light"),
  },
  {
    row: "scheme while day and night is on: not offered",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "scheme", scheme: "light" },
    to: choice(auto("sky-light", "night-dark"), "system"),
  },
  {
    row: "day and night on, E two-scheme: E's light look and Night Transit",
    from: choice(fixed("lens-dark"), "dark"),
    input: { kind: "dayNight", on: true },
    to: choice(auto("lens-light", "night-dark"), "dark"),
  },
  {
    row: "day and night on, E dark-only: Open Sky by day, E at night",
    from: choice(fixed("relay-dark"), "system"),
    input: { kind: "dayNight", on: true },
    to: choice(auto("sky-light", "relay-dark"), "system"),
  },
  {
    row: "day and night off: a card click on the experience of day, preference light",
    from: choice(auto("pixel-light", "relay-dark"), "light"),
    input: { kind: "dayNight", on: false },
    to: choice(fixed("pixel-light"), "light"),
  },
  {
    row: "day and night off: a card click on the experience of day, preference system",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "dayNight", on: false },
    to: choice(auto("sky-light", "sky-dark"), "system"),
  },
  {
    row: "day and night off from a dark-only day look",
    from: choice(auto("horizon-dark", "night-dark"), "dark"),
    input: { kind: "dayNight", on: false },
    to: choice(fixed("horizon-dark"), "dark"),
  },
  {
    row: "By day look L replaces day",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "dayLook", look: "lens-light" },
    to: choice(auto("lens-light", "night-dark"), "system"),
  },
  {
    row: "At night look L replaces night",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "nightLook", look: "relay-dark" },
    to: choice(auto("sky-light", "relay-dark"), "system"),
  },
  {
    row: "At night look L that makes the pairing equal Match Windows keeps it while latched",
    from: choice(auto("sky-light", "night-dark"), "system"),
    input: { kind: "nightLook", look: "sky-dark" },
    latched: true,
    to: choice(auto("sky-light", "sky-dark"), "system"),
  },
  {
    row: "By day look while day and night is off: ignored",
    from: choice(fixed("sky-light"), "light"),
    input: { kind: "dayLook", look: "pixel-light" },
    to: choice(fixed("sky-light"), "light"),
  },
  {
    row: "onboarding: the first card click from the D5 default becomes Match Windows",
    from: D5,
    input: { kind: "card", experience: "sky" },
    variant: "onboarding",
    to: choice(auto("sky-light", "sky-dark"), "system"),
  },
  {
    row: "onboarding: a dark-only card from the D5 default",
    from: D5,
    input: { kind: "card", experience: "night" },
    variant: "onboarding",
    to: choice(fixed("night-dark"), "system"),
  },
  {
    row: "onboarding: a pairing never survives a card click",
    from: choice(auto("lens-light", "relay-dark"), "light"),
    input: { kind: "card", experience: "pixel" },
    variant: "onboarding",
    to: choice(fixed("pixel-light"), "light"),
  },
  {
    row: "onboarding: no day-and-night switch",
    from: choice(fixed("sky-light"), "light"),
    input: { kind: "dayNight", on: true },
    variant: "onboarding",
    to: choice(fixed("sky-light"), "light"),
  },
];

describe("applyPickerInput (input table)", () => {
  for (const row of INPUT_ROWS) {
    it(row.row, () => {
      expect(applyPickerInput(row.from, row.input, row.variant ?? "settings", row.latched ?? false)).toEqual(
        row.to,
      );
    });
  }

  it("never mutates its input", () => {
    const from = choice(auto("sky-light", "night-dark"), "system");
    const copy = structuredClone(from);
    applyPickerInput(from, { kind: "card", experience: "relay" }, "settings");
    expect(from).toEqual(copy);
  });

  it("the framed card activated again changes the choice only with day and night on and a dark day look", () => {
    const pairing = choice(auto("sky-dark", "relay-dark"), "system");
    expect(derivePickerView(pairing, false, { variant: "settings", dayNightLatched: true }).framed).toBe("sky");
    expect(applyPickerInput(pairing, { kind: "card", experience: "sky" }, "settings", true)).toEqual(
      choice(auto("sky-light", "relay-dark"), "system"),
    );
    const fixedLens = choice(fixed("lens-dark"), "dark");
    expect(applyPickerInput(fixedLens, { kind: "card", experience: "lens" }, "settings")).toEqual(fixedLens);
  });
});

const NO_TAGS: Record<ExperienceId, string[]> = {
  sky: [],
  night: [],
  lens: [],
  horizon: [],
  pixel: [],
  relay: [],
};

interface ViewRow {
  row: string;
  current: PickerChoice;
  variant?: PickerVariant;
  latched?: boolean;
  framed: ExperienceId;
  dayNight: boolean;
  tags?: Partial<Record<ExperienceId, string[]>>;
  schemeRow: ReturnType<typeof derivePickerView>["schemeRow"];
  /** Previews by Windows scheme: [light, dark]. */
  previews: [Record<ExperienceId, LookId>, Record<ExperienceId, LookId>];
}

const PREVIEW_SYSTEM_LIGHT: Record<ExperienceId, LookId> = {
  sky: "sky-light",
  night: "night-dark",
  lens: "lens-light",
  horizon: "horizon-dark",
  pixel: "pixel-light",
  relay: "relay-dark",
};
const PREVIEW_DARK: Record<ExperienceId, LookId> = {
  sky: "sky-dark",
  night: "night-dark",
  lens: "lens-dark",
  horizon: "horizon-dark",
  pixel: "pixel-dark",
  relay: "relay-dark",
};

// One case per display rule, each checked in both Windows schemes.
const VIEW_ROWS: ViewRow[] = [
  {
    row: "a fixed two-scheme look frames its card and shows its scheme",
    current: choice(fixed("lens-dark"), "dark"),
    framed: "lens",
    dayNight: false,
    schemeRow: { kind: "choice", value: "dark" },
    previews: [PREVIEW_DARK, PREVIEW_DARK],
  },
  {
    row: "the selection wins over a mismatching preference for display",
    current: choice(fixed("sky-light"), "dark"),
    framed: "sky",
    dayNight: false,
    schemeRow: { kind: "choice", value: "light" },
    previews: [PREVIEW_DARK, PREVIEW_DARK],
  },
  {
    row: "Match Windows shows Match Windows and previews follow the Windows scheme",
    current: choice(auto("pixel-light", "pixel-dark"), "system"),
    framed: "pixel",
    dayNight: false,
    schemeRow: { kind: "choice", value: "system" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_DARK],
  },
  {
    row: "a dark-only experience shows Always dark",
    current: choice(fixed("horizon-dark"), "light"),
    framed: "horizon",
    dayNight: false,
    schemeRow: { kind: "alwaysDark" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_SYSTEM_LIGHT],
  },
  {
    row: "day and night: Day and Night tags, the pairing line, day-look previews",
    current: choice(auto("lens-light", "relay-dark"), "dark"),
    framed: "lens",
    dayNight: true,
    tags: { lens: ["day"], relay: ["night"] },
    schemeRow: { kind: "pairing", day: "lens-light", night: "relay-dark" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_SYSTEM_LIGHT],
  },
  {
    row: "both tags on one card when day and night share an experience",
    current: choice(auto("pixel-light", "pixel-dark"), "system"),
    latched: true,
    framed: "pixel",
    dayNight: true,
    tags: { pixel: ["day", "night"] },
    schemeRow: { kind: "pairing", day: "pixel-light", night: "pixel-dark" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_SYSTEM_LIGHT],
  },
  {
    row: "the D5 default in Settings: Open Sky framed with Day, Night Transit with Night",
    current: D5,
    framed: "sky",
    dayNight: true,
    tags: { sky: ["day"], night: ["night"] },
    schemeRow: { kind: "pairing", day: "sky-light", night: "night-dark" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_SYSTEM_LIGHT],
  },
  {
    row: "the D5 default in onboarding: the same tags and pairing, previews of the off rows",
    current: D5,
    variant: "onboarding",
    framed: "sky",
    dayNight: true,
    tags: { sky: ["day"], night: ["night"] },
    schemeRow: { kind: "pairing", day: "sky-light", night: "night-dark" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_DARK],
  },
  {
    row: "onboarding ignores a latch",
    current: choice(auto("sky-light", "sky-dark"), "system"),
    variant: "onboarding",
    latched: true,
    framed: "sky",
    dayNight: false,
    schemeRow: { kind: "choice", value: "system" },
    previews: [PREVIEW_SYSTEM_LIGHT, PREVIEW_DARK],
  },
];

describe("derivePickerView (display rules)", () => {
  for (const row of VIEW_ROWS) {
    for (const [index, prefersDark] of [false, true].entries()) {
      it(`${row.row} (Windows ${prefersDark ? "dark" : "light"})`, () => {
        const view = derivePickerView(row.current, prefersDark, {
          variant: row.variant ?? "settings",
          dayNightLatched: row.latched ?? false,
        });
        expect(view.framed).toBe(row.framed);
        expect(view.dayNight).toBe(row.dayNight);
        expect(view.tags).toEqual({ ...NO_TAGS, ...row.tags });
        expect(view.schemeRow).toEqual(row.schemeRow);
        expect(view.previews).toEqual(row.previews[index]);
        expect(view.pairing).toEqual(
          row.schemeRow.kind === "pairing" ? { day: row.schemeRow.day, night: row.schemeRow.night } : null,
        );
      });
    }
  }

  it("nothing moves when Windows changes mode: the frame follows the stored selection", () => {
    for (const current of [D5, choice(auto("sky-light", "sky-dark"), "system")]) {
      const light = derivePickerView(current, false, { variant: "settings", dayNightLatched: false });
      const dark = derivePickerView(current, true, { variant: "settings", dayNightLatched: false });
      expect(dark.framed).toBe(light.framed);
      expect(dark.tags).toEqual(light.tags);
      expect(dark.schemeRow).toEqual(light.schemeRow);
    }
  });

  it("each card previews exactly what a click on it would select", () => {
    const states = [
      D5,
      choice(fixed("sky-dark"), "dark"),
      choice(fixed("relay-dark"), "light"),
      choice(auto("lens-light", "lens-dark"), "system"),
      choice(auto("pixel-light", "horizon-dark"), "dark"),
    ];
    for (const variant of ["settings", "onboarding"] as const) {
      for (const current of states) {
        for (const prefersDark of [false, true]) {
          const view = derivePickerView(current, prefersDark, { variant, dayNightLatched: false });
          for (const experience of EXPERIENCE_IDS) {
            const next = applyPickerInput(current, { kind: "card", experience }, variant).selection;
            // While day and night is on in Settings a card shows the day look it would set.
            const expected =
              variant === "settings" && view.dayNight && next.kind === "auto"
                ? next.day
                : resolveLook(next, prefersDark);
            expect(view.previews[experience], `${variant} ${experience} ${JSON.stringify(current)}`).toBe(expected);
          }
        }
      }
    }
  });
});

describe("the day-and-night latch", () => {
  const settings = { variant: "settings", dayNightLatched: true } as const;

  it("from the D5 default in Settings, choosing a night look equal to Match Windows keeps day and night on", () => {
    // Settings initialises the latch from the stored D5 pairing.
    const latched = isDayNight(D5.selection, false);
    expect(latched).toBe(true);
    const next = applyPickerInput(D5, { kind: "nightLook", look: "sky-dark" }, "settings", latched);
    expect(next.selection).toEqual(auto("sky-light", "sky-dark"));
    const view = derivePickerView(next, false, settings);
    expect(view.dayNight).toBe(true);
    expect(view.schemeRow).toEqual({ kind: "pairing", day: "sky-light", night: "sky-dark" });
  });

  it("P-4: a re-sync to a pairing latches again, so the Pixel City card keeps day and night on", () => {
    const stored = choice(auto("sky-light", "pixel-dark"), "system");
    const latched = latchFor("settings", stored);
    expect(latched).toBe(true);
    expect(latchFor("onboarding", stored)).toBe(false);
    const next = applyPickerInput(stored, { kind: "card", experience: "pixel" }, "settings", latched);
    expect(next.selection).toEqual(auto("pixel-light", "pixel-dark"));
    expect(derivePickerView(next, false, { variant: "settings", dayNightLatched: true }).dayNight).toBe(true);
  });

  it("Cancel after latching: the re-synced fixed selection, unlatched, shows no day and night", () => {
    const view = derivePickerView(choice(fixed("lens-light"), "light"), false, {
      variant: "settings",
      dayNightLatched: false,
    });
    expect(view.dayNight).toBe(false);
    expect(view.schemeRow).toEqual({ kind: "choice", value: "light" });
    expect(Object.values(view.tags).flat()).toEqual([]);
  });

  it("while latched, a stale latch would show a fixed selection as day and night (why re-sync clears it)", () => {
    const view = derivePickerView(choice(fixed("lens-light"), "light"), false, settings);
    expect(view.dayNight).toBe(true);
  });
});

describe("day and night detection", () => {
  it("Match Windows is only a two-scheme experience's own pairing", () => {
    expect(isMatchWindows(auto("sky-light", "sky-dark"))).toBe(true);
    expect(isMatchWindows(auto("sky-light", "night-dark"))).toBe(false);
    expect(isMatchWindows(auto("night-dark", "night-dark"))).toBe(false);
    expect(isMatchWindows(fixed("sky-light"))).toBe(false);
  });

  it("the latch keeps day and night on for a pairing that equals Match Windows", () => {
    expect(isDayNight(auto("lens-light", "lens-dark"), false)).toBe(false);
    expect(isDayNight(auto("lens-light", "lens-dark"), true)).toBe(true);
    expect(isDayNight(auto("night-dark", "night-dark"), false)).toBe(true);
  });
});

describe("timing and interruptions", () => {
  it("rule 2: the switch starts at the later of the debounce's end and the accent's end", () => {
    expect(cardSwitchStartAt(1_000, 1_000)).toBe(1_180);
    expect(cardSwitchStartAt(1_100, 1_000)).toBe(1_250);
    expect(cardSwitchStartAt(1_000, 1_100)).toBe(1_280);
  });

  it("rule 1: arrowing across cards restarts the debounce from the last input", () => {
    const inputs = [0, 60, 120, 200];
    const last = inputs[inputs.length - 1];
    expect(cardSwitchStartAt(last, last)).toBe(380);
  });

  type Request = { look: LookId; id: number; commit: boolean };
  const req = (look: LookId, id: number, commit = false): Request => ({ look, id, commit });
  const idle: SwitchQueueState<Request> = { running: null, pending: null };
  const quiet = { start: null, instant: null, cancel: [], dropped: null };

  it("rule 3: a request equal to the effective look plays no transition", () => {
    const step = reduceSwitchQueue(idle, { type: "request", request: req("sky-light", 1) }, "sky-light");
    expect(step).toEqual({ ...quiet, state: idle, instant: req("sky-light", 1) });
  });

  it("rule 3: only the newest pending request is kept and starts after Settle", () => {
    let step = reduceSwitchQueue(idle, { type: "request", request: req("relay-dark", 1) }, "sky-light");
    expect(step.start).toEqual(req("relay-dark", 1));
    step = reduceSwitchQueue(step.state, { type: "request", request: req("lens-light", 2) }, "sky-light");
    expect(step.dropped).toBeNull();
    step = reduceSwitchQueue(step.state, { type: "request", request: req("pixel-dark", 3) }, "sky-light");
    expect(step.start).toBeNull();
    expect(step.dropped).toEqual(req("lens-light", 2));
    expect(step.state.pending).toEqual(req("pixel-dark", 3));
    step = reduceSwitchQueue(step.state, { type: "settled" }, "relay-dark");
    expect(step.start).toEqual(req("pixel-dark", 3));
    expect(step.state).toEqual({ running: req("pixel-dark", 3), pending: null });
    step = reduceSwitchQueue(step.state, { type: "settled" }, "pixel-dark");
    expect(step).toEqual({ ...quiet, state: idle });
  });

  it("rule 3: a pending request that equals the look after Settle applies without a transition", () => {
    let step = reduceSwitchQueue(idle, { type: "request", request: req("relay-dark", 1) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "request", request: req("relay-dark", 2) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "settled" }, "relay-dark");
    expect(step).toEqual({ ...quiet, state: idle, instant: req("relay-dark", 2) });
  });

  it("rule 5: leaving cancels the running and pending previews; the running one keeps its slot until it settles", () => {
    let step = reduceSwitchQueue(idle, { type: "request", request: req("relay-dark", 1) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "request", request: req("lens-light", 2) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "leave" }, "sky-light");
    expect(step.cancel).toEqual([req("relay-dark", 1), req("lens-light", 2)]);
    expect(step.state).toEqual({ running: req("relay-dark", 1), pending: null });
    step = reduceSwitchQueue(step.state, { type: "settled" }, "sky-light");
    expect(step).toEqual({ ...quiet, state: idle });
  });

  it("rule 5: leaving never cancels a request that commits", () => {
    let step = reduceSwitchQueue(idle, { type: "request", request: req("relay-dark", 1, true) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "request", request: req("lens-light", 2) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "leave" }, "sky-light");
    expect(step.cancel).toEqual([req("lens-light", 2)]);
    expect(step.state).toEqual({ running: req("relay-dark", 1, true), pending: null });
    step = reduceSwitchQueue(idle, { type: "request", request: req("relay-dark", 3) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "request", request: req("lens-light", 4, true) }, "sky-light");
    step = reduceSwitchQueue(step.state, { type: "leave" }, "sky-light");
    expect(step.cancel).toEqual([req("relay-dark", 3)]);
    expect(step.state.pending).toEqual(req("lens-light", 4, true));
  });

  it("rule 2 with a real accent: the switch waits for the accent, at most 100 ms past the debounce end", () => {
    expect(cardSwitchAt(1_000, null)).toBe(1_150);
    expect(cardSwitchAt(1_000, 1_016)).toBe(1_196);
    expect(cardSwitchAt(1_000, 1_090)).toBe(1_250);
    expect(cardSwitchAt(1_000, 1_400)).toBe(1_250);
  });

  const flip = {
    hidden: false,
    modalOpen: false,
    transitionRunning: false,
    changesExperience: false,
    now: 50_000,
    lastInputAt: 49_000,
    reportedAt: 30_000,
    lastFlip: null,
  };

  it("rule 6: moving the pointer counts as input", () => {
    expect(OS_FLIP_INPUT_EVENTS).toContain("pointermove");
    expect(OS_FLIP_INPUT_EVENTS).toContain("keydown");
  });

  it("rule 6: a hidden window switches at once", () => {
    expect(decideOsFlip({ ...flip, hidden: true, modalOpen: true, changesExperience: true })).toEqual({
      kind: "instant",
    });
  });

  it("rule 6: a visible window waits for modals and transitions", () => {
    expect(decideOsFlip({ ...flip, modalOpen: true })).toEqual({ kind: "waitForGates" });
    expect(decideOsFlip({ ...flip, transitionRunning: true })).toEqual({ kind: "waitForGates" });
  });

  it("rule 6: a scheme-only flip plays at once; an experience change waits 10 s without input", () => {
    expect(decideOsFlip(flip)).toEqual({ kind: "switch" });
    expect(decideOsFlip({ ...flip, changesExperience: true })).toEqual({ kind: "waitForIdle", ms: 9_000 });
    expect(decideOsFlip({ ...flip, changesExperience: true, lastInputAt: 40_000 })).toEqual({ kind: "switch" });
  });

  it("rule 6 hysteresis: a reported mode applies only once it has held for the settle time", () => {
    const settledAt = flip.now - OS_FLIP_SETTLE_MS;
    expect(decideOsFlip({ ...flip, reportedAt: settledAt + 1 })).toEqual({ kind: "hold", ms: 1 });
    expect(decideOsFlip({ ...flip, reportedAt: settledAt + 1, hidden: true })).toEqual({ kind: "hold", ms: 1 });
    expect(decideOsFlip({ ...flip, reportedAt: settledAt })).toEqual({ kind: "switch" });
  });

  it("rule 6 hysteresis: an automatic flip is never undone within the dwell, even while hidden", () => {
    const at = 1_000_000;
    const context = { ...flip, now: at + OS_FLIP_MIN_DWELL_MS - 1, reportedAt: at };
    expect(decideOsFlip({ ...context, lastFlip: { at, reverts: true } })).toEqual({ kind: "hold", ms: 1 });
    expect(decideOsFlip({ ...context, hidden: true, lastFlip: { at, reverts: true } })).toEqual({
      kind: "hold",
      ms: 1,
    });
    // A flip onwards (not back) is not held by the dwell.
    expect(decideOsFlip({ ...context, lastFlip: { at, reverts: false } })).toEqual({ kind: "switch" });
    // At the boundary the flip back plays.
    expect(
      decideOsFlip({ ...context, now: at + OS_FLIP_MIN_DWELL_MS, lastFlip: { at, reverts: true } }),
    ).toEqual({ kind: "switch" });
  });

  it("rule 6 hysteresis: the 06:40 to 07:00 flap lands one flip, not three", () => {
    // Sky at 06:40 (Windows light); dark reported at 06:45, light again at 06:52.
    const minute = 60_000;
    const toDark = { ...flip, now: 45 * minute + OS_FLIP_SETTLE_MS, reportedAt: 45 * minute };
    expect(decideOsFlip(toDark)).toEqual({ kind: "switch" });
    const back = { ...flip, now: 52 * minute + OS_FLIP_SETTLE_MS, reportedAt: 52 * minute };
    const decision = decideOsFlip({ ...back, lastFlip: { at: toDark.now, reverts: true } });
    expect(decision.kind).toBe("hold");
    expect(back.now + (decision.kind === "hold" ? decision.ms : 0)).toBe(toDark.now + OS_FLIP_MIN_DWELL_MS);
  });
});
