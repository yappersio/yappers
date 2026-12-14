import { anatomyClass } from "../ui/anatomy";
// The experience picker (design-system 10.12.3, 10.13.1 and 11.9), placed by
// Settings > Appearance (P9) and onboarding's "Pick your experience" step
// (P10). ChoiceCards with a live miniature of each look, the scheme row,
// and in Settings the day-and-night switch with its two look selects. Every
// input goes through the picker model (`applyPickerInput`); the frame moves
// at once, the card plays its pack's accent, and the whole app switches after
// the debounce and the accent (design-system 10.12.3.1). The pointer or the
// keyboard focus on a card warms that pack's kits and faces, so the click
// finds them loaded. Settings cards keep their picked look; other uncommitted
// previews roll back instantly before a route change paints.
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
  type Ref,
} from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../platform/mobileRuntime";
import type { PickerChoice } from "../../state/appearance/appearanceSchema";
import { appearanceStore, currentDocument, type AppearanceState } from "../../state/appearance/appearanceStore";
import { HubSelect, type SelectOption } from "../ui/overlay/HubSelect";
import { HubChoiceCards, type HubChoiceCardOption } from "../ui/primitive/HubChoiceCards";
import { HubSegmented } from "../ui/primitive/HubSegmented";
import { HubSwitch } from "../ui/primitive/HubSwitch";
import { HubTooltip } from "../ui/primitive/HubTooltip";
import { MEDIA_QUERIES } from "./applyAppearance";
import { useDecor } from "./decorSlots";
import { requestQuietIdle } from "../ui/portal/appQuiet";
import { prefetchExperienceStyles } from "./experienceStyles";
import { loadPackKits } from "./packRegistry";
import {
  CARD_ACCENT_WAIT_MS,
  applyPickerInput,
  cardSwitchAt,
  derivePickerView,
  latchFor,
  type PickerInput,
  type PickerVariant,
  type PickerView,
} from "./experiencePickerModel";
import {
  commitPickedLook, commitSwitch, rollbackInstantly, switchLook, switchStatusStore, warmExperience,
} from "./experienceSwitch";
import { EXPERIENCE_IDS, LOOK_IDS, isTwoScheme, type ExperienceId, type LookId } from "./experiences";
import { SwitchAccentHost, type CardAccentReport } from "./SwitchAccentHost";
import { lookLabel } from "./useAppearance";

const NO_ACCENTS: Readonly<Record<ExperienceId, number>> = {
  sky: 0,
  night: 0,
  lens: 0,
  horizon: 0,
  pixel: 0,
  relay: 0,
  terminal: 0,
};

const SCHEMES = ["light", "dark", "system"] as const;
type Scheme = (typeof SCHEMES)[number];

const CARD_ITEM = '[data-scope="choice-cards"][data-part="item"]';

function experienceOf(value: string): ExperienceId | null {
  return EXPERIENCE_IDS.find((experience) => experience === value) ?? null;
}

function lookOf(value: string): LookId | null {
  return LOOK_IDS.find((look) => look === value) ?? null;
}

function schemeOf(value: string): Scheme | null {
  return SCHEMES.find((scheme) => scheme === value) ?? null;
}

/** The experience of a switch trigger that is one of the picker's cards, else null. */
function cardOfTrigger(trigger: HTMLElement | null): ExperienceId | null {
  if (trigger === null || !trigger.matches(CARD_ITEM)) return null;
  const input = trigger.querySelector<HTMLInputElement>('[data-part="item-input"]');
  return input === null ? null : experienceOf(input.value);
}

/** The experience of the card an event target sits in (the pointer or the keyboard focus), else null. */
export function cardOfTarget(target: EventTarget | null): ExperienceId | null {
  const element = target as Partial<Element> | null;
  const item = typeof element?.closest === "function" ? element.closest<HTMLElement>(CARD_ITEM) : null;
  return cardOfTrigger(item);
}

/** A look's colour swatch, the `leading` slot of its option in the By day and At night selects. */
function LookSwatch({ look }: { look: LookId }) {
  return (
    <span className={anatomyClass("look-swatch", "root", `hub-look-${look}`)} data-hub-preview="" data-scope="look-swatch" data-part="root">
      <span data-scope="look-swatch" data-part="accent" className="hub-has-scope hub-scope-look-swatch hub-has-part hub-part-accent" />
    </span>
  );
}

/** Proper names stay English unless their catalog explicitly supplies a localized name. */
function LookName({ look }: { look: LookId }) {
  const { messages } = useI18n();
  const copy = messages.appearance;
  const entry: { name: string; variant?: string; lang?: string } = copy.looks[look];
  return (
    <>
      <span lang={entry.lang ?? "en"}>{entry.name}</span>
      {entry.variant === undefined ? null : `${copy.lookSeparator}${entry.variant}`}
    </>
  );
}

export interface ExperiencePickerViewProps {
  variant: PickerVariant;
  labelledBy: string;
  view: PickerView;
  /** The card whose switch is preparing; it shows its busy state once that passes 300 ms. */
  busy: ExperienceId | null;
  /** Bumped per card to play its switch accent. */
  accents?: Readonly<Record<ExperienceId, number>>;
  /** `trigger` is the control the input came from: the switch grows from it. */
  onInput(input: PickerInput, trigger: HTMLElement | null): void;
  /** A card's accent play started (or nothing plays): the picker schedules the switch after it. */
  onAccent?(experience: ExperienceId, report: CardAccentReport | null, playKey: number): void;
  /** The pointer or the keyboard focus is on this card: its pack is worth loading before the click. */
  onWarm?(experience: ExperienceId): void;
}

export function ExperiencePickerView({
  variant,
  labelledBy,
  view,
  busy,
  accents = NO_ACCENTS,
  onInput,
  onAccent,
  onWarm,
}: ExperiencePickerViewProps) {
  const { messages } = useI18n();
  const copy = messages.appearance;
  const mobile = isMobileRuntime();
  const PreviewArt = useDecor("PreviewArt");
  const id = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const warmed = useRef<ExperienceId | null>(null);
  useLayoutEffect(() => {
    if (variant !== "onboarding") return;
    rootRef.current?.querySelector<HTMLInputElement>('input[data-part="item-input"]:checked')
      ?.closest<HTMLElement>(CARD_ITEM)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [variant, view.framed]);
  const schemeLabelId = `${id}-scheme`;
  const selectIds = { dayLook: `${id}-day`, nightLook: `${id}-night` } as const;

  const find = (selector: string) => rootRef.current?.querySelector<HTMLElement>(selector) ?? null;
  const warm = (target: EventTarget | null) => {
    const experience = cardOfTarget(target);
    if (experience === null || experience === warmed.current) return;
    warmed.current = experience;
    onWarm?.(experience);
  };
  const cardInput = (value: string) => {
    const experience = experienceOf(value);
    if (experience === null) return;
    const input = find(`[data-part="item-input"][value="${experience}"]`);
    onInput({ kind: "card", experience }, input?.closest<HTMLElement>(CARD_ITEM) ?? null);
  };

  const row = view.schemeRow;
  // A dark-only look says "Always dark" on its own card; the row under the grid stays quiet (#112).
  const note =
    row.kind === "pairing"
        // #29: which look shows when; the switch under it already says it follows the OS's mode.
        ? copy.pairingLine(lookLabel(copy, row.day), lookLabel(copy, row.night))
        : "";
  const schemeOptions = [
    { value: "light", label: copy.schemeLight },
    { value: "dark", label: copy.schemeDark },
    { value: "system", label: copy.schemeSystem },
  ];

  const cards: HubChoiceCardOption[] = EXPERIENCE_IDS.map((experience) => {
    const look = view.previews[experience];
    const entry: { name: string; description: string; lang?: string } =
      copy.experiences[experience];
    return {
      value: experience,
      // D7: named by the name and the scheme tag (the label), then the tags (`tagInName`).
      label: (
        <span data-part="heading" className="hub-has-part hub-part-heading">
          <span data-part="name" data-type="author" data-truncate="" lang={entry.lang ?? "en"}
            className="hub-has-part hub-part-name">
            {entry.name}
          </span>{" "}
          <span data-part="scheme-tag" data-type="micro" className="hub-has-part hub-part-scheme-tag">
            {isTwoScheme(experience) ? copy.schemeTagBoth : copy.schemeTagDarkOnly}
          </span>
        </span>
      ),
      description: (
        <HubTooltip kind="truncation" content={entry.description}>
          <span data-part="description" data-truncate="" className="hub-has-part hub-part-description">
            {entry.description}
          </span>
        </HubTooltip>
      ),
      preview: (
        <span className={anatomyClass(undefined, "preview", `hub-look-${look}`)} data-hub-preview="" data-part="preview" data-look={look}>
          <span data-part="backdrop" className="hub-has-part hub-part-backdrop" />
          {/* A phone shows each look as a phone, never as a desktop window. */}
          <PreviewArt look={look} form={mobile ? "phone" : "window"} />
          <SwitchAccentHost
            look={look}
            playKey={accents[experience]}
            onAccent={(report, playKey) => onAccent?.(experience, report, playKey)}
          />
        </span>
      ),
      // #29: with two looks, the card on screen now says so; the frame stays on the chosen light-mode look.
      tag: [...view.tags[experience].map((tag) => (tag === "day" ? copy.dayTag : copy.nightTag)),
        ...(variant === "settings" && view.dayNight && view.active === experience ? [copy.activeTag] : [])],
      busy: busy === experience,
    };
  });

  return (
    <div
      ref={rootRef}
      data-scope="experience-picker"
      data-part="root"
      data-variant={variant}
      onPointerOver={(event) => warm(event.target)}
      onFocus={(event) => warm(event.target)} className="hub-has-scope hub-scope-experience-picker hub-has-part hub-part-root"
    >
      <HubChoiceCards
        legend={copy.experienceGroupLabel}
        labelledBy={labelledBy}
        tagInName
        options={cards}
        value={view.framed}
        // The picker's card schedule owns the debounce (design-system 10.12.3.1 rules 1 and 2).
        debounceMs={0}
        onValueChange={cardInput}
        // The framed card again: with day and night on, it resets the day look to the card's light look.
        onActivate={cardInput}
      />

      <div data-part="scheme-row" data-kind={row.kind} className="hub-has-part hub-part-scheme-row">
        <span id={schemeLabelId} data-part="scheme-label" data-type="section-label" className="hub-has-part hub-part-scheme-label hub-visually-hidden">
          {copy.schemeLabel}
        </span>
        {/* One reserved cell: the control and the note take the same space whichever shows. */}
        <div data-part="scheme-slot" className="hub-has-part hub-part-scheme-slot">
          <div
            data-part="scheme-group"
            data-hidden={row.kind === "choice" ? undefined : ""}
            inert={row.kind !== "choice"} className="hub-has-part hub-part-scheme-group"
          >
            <HubSegmented
              aria-labelledby={schemeLabelId}
              label={copy.schemeLabel}
              phone={variant === "settings" ? "select" : undefined}
              options={schemeOptions}
              value={row.kind === "choice" ? row.value : ""}
              onValueChange={(value) => {
                const scheme = schemeOf(value);
                if (scheme === null) return;
                const index = SCHEMES.indexOf(scheme);
                const item = rootRef.current?.querySelectorAll<HTMLElement>(
                  '[data-part="scheme-group"] [data-scope="segmented"][data-part="item"]',
                )[index];
                onInput({ kind: "scheme", scheme }, item ?? null);
              }}
            />
          </div>
          <HubTooltip kind="truncation" content={note}>
            <span
              data-part="scheme-note"
              data-type="caption"
              data-truncate=""
              data-hidden={row.kind === "choice" ? "" : undefined} className="hub-has-part hub-part-scheme-note"
            >
              {note}
            </span>
          </HubTooltip>
        </div>
      </div>

      {variant === "settings" ? (
        <div data-part="day-night" className="hub-has-part hub-part-day-night">
          <HubSwitch
            checked={view.dayNight}
            label={copy.dayNightSwitch}
            onCheckedChange={(on) =>
              onInput({ kind: "dayNight", on }, find('[data-part="day-night"] [data-scope="switch"][data-part="root"]'))
            }
          />
          <div data-part="day-night-body" data-state={view.dayNight ? "open" : "closed"} inert={!view.dayNight} className="hub-has-part hub-part-day-night-body">
            <div data-part="day-night-lists" className="hub-has-part hub-part-day-night-lists">
              {(["dayLook", "nightLook"] as const).map((kind) => {
                const options: SelectOption[] = LOOK_IDS.map((look) => ({
                  value: look,
                  label: lookLabel(copy, look),
                  labelNode: <LookName look={look} />,
                  leading: <LookSwatch look={look} />,
                }));
                const pairing = view.pairing;
                return (
                  <HubSelect
                    key={kind}
                    id={selectIds[kind]}
                    label={kind === "dayLook" ? copy.dayLookLabel : copy.nightLookLabel}
                    value={pairing === null ? null : kind === "dayLook" ? pairing.day : pairing.night}
                    placeholder={copy.lookPlaceholder}
                    options={options}
                    onValueChange={(value) => {
                      const look = lookOf(value);
                      if (look !== null) onInput({ kind, look }, document.getElementById(selectIds[kind]));
                    }}
                  />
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
  // Only the desktop picker needs the other packs. Warm one per quiet
  // slice, sharing the hover/click promises, and stop as soon as it closes.
  useEffect(() => {
    if (isMobileRuntime()) return;
    let cancelled = false;
    let cancelIdle: (() => void) | undefined;
    const remaining = [...EXPERIENCE_IDS];
    const next = () => {
      if (cancelled || !remaining.length) return;
      cancelIdle = requestQuietIdle(() => {
        if (cancelled || document.hidden) return;
        // A hint can fill the HTTP cache but must not attach a full
        // inactive skin. Hover, focus and activation promote the choice.
        const id = remaining.shift()!;
        void Promise.allSettled([prefetchExperienceStyles(id), loadPackKits(id)]).then(next);
      });
    };
    next();
    return () => {
      cancelled = true;
      cancelIdle?.();
    };
  }, []);
  // The card the running switch came from, while it prepares (the card shows busy past 300 ms).
  const busyCard = useStore(switchStatusStore, (state) =>
    state.phase === "preparing" ? cardOfTrigger(state.trigger) : null,
  );

  const choiceRef = useRef(choice);
  choiceRef.current = choice;
  /** The newest request handed to the switch, until it lands or is dropped. */
  const requested = useRef<{ token: number; choice: PickerChoice } | null>(null);
  const tokens = useRef(0);
  /** The play keys handed to the cards' accents, ahead of the render that shows them. */
  const playKeys = useRef<Record<ExperienceId, number>>({ ...NO_ACCENTS });
  const alive = useRef(false);
  const launchRef = useRef<(next: PickerChoice, trigger: HTMLElement | null, picked?: boolean) => void>(() => undefined);
  const schedule = useRef<CardSchedule | null>(null);
  schedule.current ??= createCardSchedule({
    now: () => performance.now(),
    setTimer(callback, ms) {
      const id = window.setTimeout(callback, ms);
      return () => window.clearTimeout(id);
    },
    launch: (next, trigger) => launchRef.current(next, trigger, true),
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

  launchRef.current = (next, trigger, picked = false) => {
    if (!alive.current) return;
    const token = ++tokens.current;
    requested.current = { token, choice: next };
    const switchChoice = picked && variant === "settings" ? commitPickedLook : switchLook;
    void switchChoice(
      { selection: next.selection, schemePreference: next.schemePreference },
      { trigger: trigger ?? undefined },
    ).catch(() => undefined).then(() => {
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
        return committed;
      },
    }),
    [],
  );

  const view = derivePickerView(choice, prefersDark, { variant, dayNightLatched: latched });

  const onInput = (input: PickerInput, trigger: HTMLElement | null) => {
    const next = applyPickerInput(choice, input, variant, latched);
    // The framed card activated again changes the choice only in the day-and-night case.
    if (input.kind === "card" && sameChoice(next, choice)) return;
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
    void warmExperience(input.experience);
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
      onWarm={warmExperience}
    />
  );
}
