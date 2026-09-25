// The experience picker (design-system 10.12.3, 10.13.1 and 11.9), placed by
// Settings > Appearance (P9) and onboarding's "Pick your experience" step
// (P10). Six cards with a live miniature of each look, the scheme row, and in
// Settings the day-and-night switch with its two look lists. Every input goes
// through the picker model (`applyPickerInput`); the frame moves at once, the
// card plays its pack's accent, and the whole app switches after the debounce
// and the accent (design-system 10.12.3.1). Leaving with an uncommitted
// preview rolls back instantly, before the route change paints.
//
// The choice the picker is about to apply is committed through its handle:
// P10's Continue and Enter on a card, and P9's Keep changes, call
// `commit()`, never `pick()` with the store's document.
//
// `ExperiencePickerView` renders from props only (markup tests, the token
// gallery's state matrix); `ExperiencePicker` connects it to the stores.

import {
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
  type Ref,
} from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import type { PickerChoice } from "../../state/appearance/appearanceSchema";
import { appearanceStore, currentDocument, type AppearanceState } from "../../state/appearance/appearanceStore";
import { MEDIA_QUERIES } from "./applyAppearance";
import { useDecor } from "./decorSlots";
import {
  CARD_ACCENT_WAIT_MS,
  applyPickerInput,
  cardSwitchAt,
  derivePickerView,
  latchFor,
  nextRadioIndex,
  type PickerInput,
  type PickerVariant,
  type PickerView,
} from "./experiencePickerModel";
import { commitSwitch, rollbackInstantly, switchLook, switchStatusStore } from "./experienceSwitch";
import { EXPERIENCE_IDS, LOOK_IDS, isTwoScheme, type ExperienceId } from "./experiences";
import { SwitchAccentHost, type CardAccentReport } from "./SwitchAccentHost";
import { lookLabel } from "./useAppearance";

const NO_ACCENTS: Readonly<Record<ExperienceId, number>> = {
  sky: 0,
  night: 0,
  lens: 0,
  horizon: 0,
  pixel: 0,
  relay: 0,
};

export interface ExperiencePickerViewProps {
  variant: PickerVariant;
  labelledBy: string;
  view: PickerView;
  /** The card showing its busy state (preparation past 300 ms). */
  busy: ExperienceId | null;
  /** Bumped per card to play its switch accent. */
  accents?: Readonly<Record<ExperienceId, number>>;
  /** `trigger` is the control the input came from: the switch grows from it. */
  onInput(input: PickerInput, trigger: HTMLElement | null): void;
  /** A card's accent play started (or nothing plays): the picker schedules the switch after it. */
  onAccent?(experience: ExperienceId, report: CardAccentReport | null, playKey: number): void;
}

/** Arrow, Home and End keys over a radio group; selection follows focus. Modified keys pass. */
function radioKey(
  event: KeyboardEvent<HTMLElement>,
  index: number,
  count: number,
  select: (next: number, element: HTMLElement) => void,
): void {
  const next = nextRadioIndex(event.key, event, index, count);
  if (next === null) return;
  event.preventDefault();
  const group = event.currentTarget.closest<HTMLElement>('[role="radiogroup"]');
  const target = group?.querySelectorAll<HTMLElement>('[role="radio"]')[next];
  if (target === undefined) return;
  target.focus();
  select(next, target);
}

function isPlainKey(event: KeyboardEvent<HTMLElement>): boolean {
  return !event.altKey && !event.ctrlKey && !event.metaKey;
}

export function ExperiencePickerView({
  variant,
  labelledBy,
  view,
  busy,
  accents = NO_ACCENTS,
  onInput,
  onAccent,
}: ExperiencePickerViewProps) {
  const { messages } = useI18n();
  const copy = messages.appearance;
  const PreviewArt = useDecor("PreviewArt");
  const id = useId();
  const schemeLabelId = `${id}-scheme`;
  const dayListId = `${id}-day`;
  const nightListId = `${id}-night`;
  const dayNightBodyId = `${id}-day-night`;

  const schemeOptions = [
    { value: "light", label: copy.schemeLight },
    { value: "dark", label: copy.schemeDark },
    { value: "system", label: copy.schemeSystem },
  ] as const;
  const row = view.schemeRow;
  const note =
    row.kind === "alwaysDark"
      ? copy.schemeAlwaysDark
      : row.kind === "pairing"
        ? variant === "settings"
          ? copy.schemeFollowsWindows
          : copy.pairingLine(lookLabel(copy, row.day), lookLabel(copy, row.night))
        : "";

  return (
    <div data-scope="experience-picker" data-part="root" data-variant={variant}>
      <div role="radiogroup" aria-labelledby={labelledBy} data-part="grid">
        {EXPERIENCE_IDS.map((experience, index) => {
          const selected = view.framed === experience;
          const look = view.previews[experience];
          const tags = view.tags[experience];
          const cardId = `${id}-${experience}`;
          const labelIds = [
            `${cardId}-name`,
            `${cardId}-scheme`,
            ...tags.map((tag) => `${cardId}-${tag}`),
          ].join(" ");
          return (
            <div
              key={experience}
              role="radio"
              aria-checked={selected}
              aria-labelledby={labelIds}
              aria-describedby={`${cardId}-description`}
              aria-busy={busy === experience || undefined}
              tabIndex={selected ? 0 : -1}
              data-part="card"
              data-experience={experience}
              data-selected={selected ? "" : undefined}
              data-busy={busy === experience ? "" : undefined}
              onClick={(event) => onInput({ kind: "card", experience }, event.currentTarget)}
              onKeyDown={(event) => {
                if (event.key === " " && isPlainKey(event)) {
                  event.preventDefault();
                  onInput({ kind: "card", experience }, event.currentTarget);
                  return;
                }
                radioKey(event, index, EXPERIENCE_IDS.length, (next, element) =>
                  onInput({ kind: "card", experience: EXPERIENCE_IDS[next] }, element),
                );
              }}
            >
              <div className={`hub-look-${look}`} data-hub-preview="" data-part="preview" data-look={look}>
                <div data-part="backdrop" />
                <PreviewArt look={look} />
                <SwitchAccentHost
                  look={look}
                  playKey={accents[experience]}
                  onAccent={(report, playKey) => onAccent?.(experience, report, playKey)}
                />
                {tags.length > 0 ? (
                  <span data-part="tags">
                    {tags.map((tag) => (
                      <span key={tag} id={`${cardId}-${tag}`} data-part="item-tag" data-tag={tag} data-type="badge">
                        {tag === "day" ? copy.dayTag : copy.nightTag}
                      </span>
                    ))}
                  </span>
                ) : null}
                <span data-part="busy">
                  <span data-part="busy-dot" />
                  <span data-part="busy-dot" />
                  <span data-part="busy-dot" />
                </span>
              </div>
              <div data-part="body">
                <span data-part="heading">
                  <span id={`${cardId}-name`} data-part="name" data-type="author" data-truncate="" lang="en">
                    {copy.experiences[experience].name}
                  </span>
                  <span id={`${cardId}-scheme`} data-part="scheme-tag" data-type="micro">
                    {isTwoScheme(experience) ? copy.schemeTagBoth : copy.schemeTagDarkOnly}
                  </span>
                </span>
                <span id={`${cardId}-description`} data-part="description" data-type="caption" data-truncate="">
                  {copy.experiences[experience].description}
                </span>
              </div>
            </div>
          );
        })}
      </div>

      <div data-part="scheme-row" data-kind={row.kind}>
        <span id={schemeLabelId} data-part="scheme-label" data-type="section-label">
          {copy.schemeLabel}
        </span>
        {/* One reserved cell: the control and the note take the same space whichever shows. */}
        <div data-part="scheme-slot">
          <div
            role="radiogroup"
            aria-labelledby={schemeLabelId}
            data-part="scheme-group"
            data-hidden={row.kind === "choice" ? undefined : ""}
            inert={row.kind !== "choice"}
          >
            {schemeOptions.map((option, index) => {
              const selected = row.kind === "choice" && row.value === option.value;
              return (
                <button
                  key={option.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  tabIndex={selected ? 0 : -1}
                  data-part="scheme-option"
                  data-selected={selected ? "" : undefined}
                  data-type="button"
                  onClick={(event) => onInput({ kind: "scheme", scheme: option.value }, event.currentTarget)}
                  onKeyDown={(event) =>
                    radioKey(event, index, schemeOptions.length, (next, element) =>
                      onInput({ kind: "scheme", scheme: schemeOptions[next].value }, element),
                    )
                  }
                >
                  {option.label}
                </button>
              );
            })}
          </div>
          <span
            data-part="scheme-note"
            data-type="caption"
            data-truncate=""
            data-hidden={row.kind === "choice" ? "" : undefined}
          >
            {note}
          </span>
        </div>
      </div>

      {variant === "settings" ? (
        <div data-part="day-night">
          <button
            type="button"
            role="switch"
            aria-checked={view.dayNight}
            aria-controls={dayNightBodyId}
            aria-describedby={`${dayNightBodyId}-description`}
            data-part="day-night-switch"
            data-state={view.dayNight ? "checked" : "unchecked"}
            onClick={(event) => onInput({ kind: "dayNight", on: !view.dayNight }, event.currentTarget)}
          >
            <span data-part="switch-label" data-type="nav-item">
              {copy.dayNightSwitch}
            </span>
            <span data-part="switch-track" aria-hidden="true">
              <span data-part="switch-thumb" />
            </span>
          </button>
          <span id={`${dayNightBodyId}-description`} data-part="switch-description" data-type="caption">
            {copy.dayNightDescription}
          </span>
          <div
            id={dayNightBodyId}
            data-part="day-night-body"
            data-state={view.dayNight ? "open" : "closed"}
            inert={!view.dayNight}
          >
            <div data-part="day-night-lists">
              {(["dayLook", "nightLook"] as const).map((kind) => {
                const listId = kind === "dayLook" ? dayListId : nightListId;
                const current = view.pairing === null ? null : kind === "dayLook" ? view.pairing.day : view.pairing.night;
                return (
                  <div key={kind} data-part="look-list">
                    <span id={listId} data-part="look-list-label" data-type="section-label">
                      {kind === "dayLook" ? copy.dayLookLabel : copy.nightLookLabel}
                    </span>
                    <div role="radiogroup" aria-labelledby={listId} data-part="look-options">
                      {LOOK_IDS.map((look, index) => {
                        const selected = current === look;
                        const entry: { name: string; variant?: string } = copy.looks[look];
                        return (
                          <button
                            key={look}
                            type="button"
                            role="radio"
                            aria-checked={selected}
                            tabIndex={selected || (current === null && index === 0) ? 0 : -1}
                            data-part="look-option"
                            data-selected={selected ? "" : undefined}
                            onClick={(event) => onInput({ kind, look }, event.currentTarget)}
                            onKeyDown={(event) =>
                              radioKey(event, index, LOOK_IDS.length, (next, element) =>
                                onInput({ kind, look: LOOK_IDS[next] }, element),
                              )
                            }
                          >
                            <span className={`hub-look-${look}`} data-hub-preview="" data-part="swatch" aria-hidden="true">
                              <span data-part="swatch-accent" />
                            </span>
                            <span data-part="look-name" data-type="caption" data-truncate="">
                              <span lang="en">{entry.name}</span>
                              {entry.variant === undefined ? null : `${copy.lookSeparator}${entry.variant}`}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function subscribeDark(listener: () => void): () => void {
  const list = window.matchMedia(MEDIA_QUERIES.dark);
  list.addEventListener("change", listener);
  return () => list.removeEventListener("change", listener);
}

/** Windows' current light or dark mode, live (cards preview what a click would select now). */
function usePrefersDark(): boolean {
  return useSyncExternalStore(
    subscribeDark,
    () => window.matchMedia(MEDIA_QUERIES.dark).matches,
    () => false,
  );
}

function choiceOf(state: AppearanceState): PickerChoice {
  const document = currentDocument(state);
  return { selection: document.selection, schemePreference: document.schemePreference };
}

function sameChoice(a: PickerChoice, b: PickerChoice): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export interface ExperiencePickerHandle {
  /**
   * Commits the choice the picker shows now (also one still waiting for its
   * debounce or its switch): stores it with `pick()`, and the newest switch
   * queued or running for it becomes the committing one, so no preview is
   * left once it settles. Announces the look once, at Settle, which is also
   * when it resolves.
   */
  commit(): Promise<void>;
}

export interface ExperiencePickerProps {
  variant: PickerVariant;
  labelledBy: string;
  ref?: Ref<ExperiencePickerHandle>;
}

export interface CardScheduleHost {
  now(): number;
  /** Calls `callback` after `ms`; returns its canceller. */
  setTimer(callback: () => void, ms: number): () => void;
  /** Hands the choice to the switch. */
  launch(choice: PickerChoice, trigger: HTMLElement | null): void;
}

/**
 * The card schedule of design-system 10.12.3.1 rules 1 and 2, one-shot per
 * card input: the switch launches once, at the debounce end, or after the
 * card's accent when one plays, never more than 100 ms later. A report from a
 * superseded play, a report after the launch, and anything after `cancel()`
 * (a commit, leaving, a newer input) are ignored.
 */
export interface CardSchedule {
  card(experience: ExperienceId, playKey: number, next: PickerChoice, trigger: HTMLElement | null): void;
  accent(experience: ExperienceId, playKey: number, report: CardAccentReport | null): void;
  cancel(): void;
  /** A card input still waits for its launch. */
  waiting(): boolean;
}

interface ScheduledCard {
  experience: ExperienceId;
  playKey: number;
  inputAt: number;
  next: PickerChoice;
  trigger: HTMLElement | null;
  done: boolean;
  stopTimer: () => void;
}

export function createCardSchedule(host: CardScheduleHost): CardSchedule {
  let current: ScheduledCard | null = null;
  const stop = (entry: ScheduledCard) => {
    entry.done = true;
    entry.stopTimer();
    if (current === entry) current = null;
  };
  const startAt = (entry: ScheduledCard, time: number) => {
    entry.stopTimer();
    entry.stopTimer = host.setTimer(
      () => {
        if (entry.done) return;
        stop(entry);
        host.launch(entry.next, entry.trigger);
      },
      Math.max(0, time - host.now()),
    );
  };
  return {
    card(experience, playKey, next, trigger) {
      if (current !== null) stop(current);
      const entry: ScheduledCard = {
        experience,
        playKey,
        inputAt: host.now(),
        next,
        trigger,
        done: false,
        stopTimer: () => undefined,
      };
      current = entry;
      // The latest launch, when the accent is late or never reports.
      startAt(entry, cardSwitchAt(entry.inputAt, null) + CARD_ACCENT_WAIT_MS);
    },
    accent(experience, playKey, report) {
      const entry = current;
      if (entry === null || entry.done || entry.experience !== experience || entry.playKey !== playKey) return;
      startAt(entry, cardSwitchAt(entry.inputAt, report === null ? null : report.startedAt));
    },
    cancel() {
      if (current !== null) stop(current);
    },
    waiting: () => current !== null,
  };
}

export function ExperiencePicker({ variant, labelledBy, ref }: ExperiencePickerProps) {
  const stored = useStore(appearanceStore, (state) => currentDocument(state));
  const [choice, setChoice] = useState<PickerChoice>(() => choiceOf(appearanceStore.getState()));
  const [latched, setLatched] = useState(() => latchFor(variant, choiceOf(appearanceStore.getState())));
  const [accents, setAccents] = useState(NO_ACCENTS);
  const prefersDark = usePrefersDark();
  const busyTrigger = useStore(switchStatusStore, (state) => (state.phase === "busy" ? state.trigger : null));

  const choiceRef = useRef(choice);
  choiceRef.current = choice;
  /** The newest request handed to the switch, until it lands or is dropped. */
  const requested = useRef<{ token: number; choice: PickerChoice } | null>(null);
  const tokens = useRef(0);
  /** The play keys handed to the cards' accents, ahead of the render that shows them. */
  const playKeys = useRef<Record<ExperienceId, number>>({ ...NO_ACCENTS });
  const alive = useRef(false);
  const launchRef = useRef<(next: PickerChoice, trigger: HTMLElement | null) => void>(() => undefined);
  const schedule = useRef<CardSchedule | null>(null);
  schedule.current ??= createCardSchedule({
    now: () => performance.now(),
    setTimer(callback, ms) {
      const id = window.setTimeout(callback, ms);
      return () => window.clearTimeout(id);
    },
    launch: (next, trigger) => launchRef.current(next, trigger),
  });
  const cards = schedule.current;

  /** A change made elsewhere (Cancel, Reset, a palette command, a rollback) replaces the local choice. */
  const resync = () => {
    const next = choiceOf(appearanceStore.getState());
    setChoice((current) => (sameChoice(current, next) ? current : next));
    setLatched(latchFor(variant, next));
  };

  useEffect(() => {
    const next = choiceOf(appearanceStore.getState());
    const request = requested.current;
    if (request !== null) {
      // Our own request landed; anything in between is ours too.
      if (sameChoice(request.choice, next)) requested.current = null;
      return;
    }
    if (cards.waiting() || sameChoice(choiceRef.current, next)) return;
    resync();
  }, [stored.selection, stored.schemePreference]);

  // Every visit starts from what is stored; leaving with an uncommitted preview
  // rolls back before paint (rule 5). The rollback waits one microtask so
  // StrictMode's and Fast Refresh's remount (same commit) cancels it.
  useLayoutEffect(() => {
    alive.current = true;
    const next = choiceOf(appearanceStore.getState());
    setChoice((current) => (sameChoice(current, next) ? current : next));
    setLatched(latchFor(variant, next));
    return () => {
      alive.current = false;
      cards.cancel();
      requested.current = null;
      queueMicrotask(() => {
        if (!alive.current) rollbackInstantly();
      });
    };
  }, [variant]);

  launchRef.current = (next, trigger) => {
    if (!alive.current) return;
    const token = ++tokens.current;
    requested.current = { token, choice: next };
    void switchLook(
      { selection: next.selection, schemePreference: next.schemePreference },
      { origin: trigger?.getBoundingClientRect(), trigger: trigger ?? undefined },
    ).then(() => {
      if (requested.current?.token !== token) return;
      requested.current = null;
      // Dropped or cancelled rather than applied: show what is stored.
      if (alive.current && !cards.waiting() && !sameChoice(choiceOf(appearanceStore.getState()), next)) {
        resync();
      }
    });
  };

  useImperativeHandle(
    ref,
    () => ({
      commit() {
        cards.cancel();
        requested.current = null;
        const current = choiceRef.current;
        const committed = commitSwitch({
          selection: current.selection,
          schemePreference: current.schemePreference,
        });
        appearanceStore.getState().pick(current);
        return committed;
      },
    }),
    [],
  );

  const view = derivePickerView(choice, prefersDark, { variant, dayNightLatched: latched });
  const busyCard =
    busyTrigger === null
      ? null
      : (EXPERIENCE_IDS.find((experience) => busyTrigger.dataset.experience === experience) ?? null);

  const onInput = (input: PickerInput, trigger: HTMLElement | null) => {
    const next = applyPickerInput(choice, input, variant, latched);
    // The latch holds whenever day and night was on during this visit.
    if (input.kind === "dayNight") setLatched(input.on);
    else if (variant === "settings" && view.dayNight) setLatched(true);
    setChoice(next);
    cards.cancel();
    if (input.kind !== "card") {
      launchRef.current(next, trigger);
      return;
    }
    // Rules 1 and 2: the frame moves now, the accent plays, the app follows
    // after both, never more than 100 ms late when the accent is slow.
    const playKey = playKeys.current[input.experience] + 1;
    playKeys.current = { ...playKeys.current, [input.experience]: playKey };
    cards.card(input.experience, playKey, next, trigger);
    requested.current = { token: ++tokens.current, choice: next };
    setAccents(playKeys.current);
  };

  const onAccent = (experience: ExperienceId, report: CardAccentReport | null, playKey: number) => {
    if (alive.current) cards.accent(experience, playKey, report);
  };

  return (
    <ExperiencePickerView
      variant={variant}
      labelledBy={labelledBy}
      view={view}
      busy={busyCard}
      accents={accents}
      onInput={onInput}
      onAccent={onAccent}
    />
  );
}
