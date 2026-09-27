// The onboarding card (design-system 10.13): the one card of every
// pre-product screen, centred in the OnboardingStage slot's card frame. It
// is `md` (520 px) for every step but the picker, which is `lg` (672 px: a
// 576 px content box and 48 px padding). It carries the pack's `Frame`
// (Horizon's rim, Relay's brackets, Pixel's notches), the step's header (a
// back control, the stepper over the journey's path, the title and a lead),
// the body, a reserved feedback area that never grows and the actions row.
// The look of the card itself is each experience's block in
// styles/skins/onboarding.css.

import { ArrowLeft } from "lucide-react";
import {
  useEffect,
  useId,
  useRef,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubStepper, type HubStepperStep } from "../../shared/ui/primitive/HubStepper";
import { KeptThrough } from "./visual/OnboardingStage";

/** Which way this device joins (design-system 10.13: Import and Pair replace Account and Backup). */
export type OnboardingPath = "create" | "import" | "pair";

export type OnboardingStep =
  | "experience"
  | "account"
  | "backup"
  | "profile"
  | "import"
  | "pair"
  | "ready";

/**
 * The steps of each path. Profile setup is offered only in the create
 * session (an imported or paired account brings its profile), so the import
 * and pair paths show no Profile step.
 */
const PATHS: Readonly<Record<OnboardingPath, readonly OnboardingStep[]>> = {
  create: ["experience", "account", "backup", "profile", "ready"],
  import: ["experience", "import", "ready"],
  pair: ["experience", "pair", "ready"],
};

let journeyPath: OnboardingPath = "create";

/**
 * Remembers the path the user chose at Entry, so the finalization card
 * (mounted by the shell gate, outside the onboarding route) shows the same
 * stepper. UI-local: nothing is stored.
 */
export function setOnboardingPath(path: OnboardingPath): void {
  journeyPath = path;
}

export function onboardingPath(): OnboardingPath {
  return journeyPath;
}

type Catalog = ReturnType<typeof useI18n>["messages"]["onboarding"];

function stepLabel(step: OnboardingStep, copy: Catalog): string {
  switch (step) {
    case "experience":
      return copy.stepExperience;
    case "account":
      return copy.stepAccount;
    case "backup":
      return copy.stepBackup;
    case "profile":
      return copy.stepProfile;
    case "import":
      return copy.stepImport;
    case "pair":
      return copy.stepPair;
    case "ready":
      return copy.stepReady;
  }
}

/** The stepper's rows for `step` on `path` (exported for the markup tests). */
export function stepperSteps(
  path: OnboardingPath,
  step: OnboardingStep,
  copy: Catalog,
): HubStepperStep[] {
  const steps = PATHS[path];
  const current = steps.indexOf(step);
  return steps.map((id, index) => ({
    id,
    label: stepLabel(id, copy),
    status: index < current ? "done" : index === current ? "current" : "upcoming",
  }));
}

export interface OnboardingCardProps {
  size?: "md" | "lg";
  /** The journey step the stepper marks; none for startup and recovery cards. */
  step?: OnboardingStep;
  /** Defaults to the path chosen at Entry. */
  path?: OnboardingPath;
  title: string;
  /** The title's id, for a control inside the card that the title names. */
  titleId?: string;
  /** The display role (the picker and the welcome, capped at 40 px by the skin) or the page title. */
  titleRole?: "display" | "page-title";
  /** The product mark above the title (the picker's card). */
  wordmark?: boolean;
  lead?: ReactNode;
  back?: { label: string; onBack(): void; disabled?: boolean };
  /** The reserved feedback area's content: callouts, error lines, diagnostic codes. */
  feedback?: ReactNode;
  /** How many lines the feedback area reserves (Import reserves three; 0: a step that has none). */
  feedbackLines?: 0 | 1 | 2 | 3;
  actions?: ReactNode;
  /** Renders the card as a form. */
  onSubmit?(event: FormEvent<HTMLFormElement>): void;
  onKeyDown?(event: KeyboardEvent<HTMLElement>): void;
  /** The card reports progress: its body is a polite status region. */
  status?: boolean;
  /** A stand-in painted under the handoff: hidden from assistive technology and inert. */
  ghost?: boolean;
  children?: ReactNode;
}

export function OnboardingCard({
  size = "md",
  step,
  path,
  title,
  titleId: titleIdProp,
  titleRole = "page-title",
  wordmark = false,
  lead,
  back,
  feedback,
  feedbackLines = 1,
  actions,
  onSubmit,
  onKeyDown,
  status = false,
  ghost = false,
  children,
}: OnboardingCardProps) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const Frame = useDecor("Frame");
  const Wordmark = useDecor("Wordmark");
  const ownTitleId = useId();
  const titleId = titleIdProp ?? ownTitleId;
  const titleRef = useRef<HTMLHeadingElement>(null);
  const steps = step === undefined ? null : stepperSteps(path ?? journeyPath, step, copy);
  const number = steps === null ? 0 : steps.findIndex((row) => row.status === "current") + 1;

  // A new step takes focus at its title when the control that led here is
  // gone (a field that autofocuses keeps it). Runs after the commit's own
  // autofocus, reading only the focused element.
  useEffect(() => {
    if (ghost) return;
    const active = document.activeElement;
    if (active !== null && active !== document.body && active.isConnected) return;
    titleRef.current?.focus({ preventScroll: true });
  }, [ghost, step]);

  // The pack's Frame changes component with the look; the body inside stays mounted.
  const body = (
    <KeptThrough part="card-body" frame={(mount) => <Frame as="div">{mount}</Frame>}>
      <div data-scope="onboarding-card" data-part="body">
        <header data-scope="onboarding-card" data-part="header">
          <div data-scope="onboarding-card" data-part="topline">
            {back !== undefined ? (
              <span data-scope="onboarding-card" data-part="back">
                <HubIconButton
                  size="sm"
                  label={back.label}
                  icon={<ArrowLeft aria-hidden="true" size={18} />}
                  onClick={back.onBack}
                  disabled={back.disabled}
                />
              </span>
            ) : null}
            {wordmark ? (
              <span data-scope="onboarding-card" data-part="wordmark">
                <Wordmark size="md" />
              </span>
            ) : null}
            {steps !== null ? (
              <div
                data-scope="onboarding-card"
                data-part="progress"
                role="group"
                aria-label={copy.progressLabel}
              >
                <HubStepper steps={steps} />
              </div>
            ) : null}
          </div>
          <h1
            ref={titleRef}
            id={titleId}
            tabIndex={-1}
            data-scope="onboarding-card"
            data-part="title"
            data-type={titleRole}
          >
            {number > 0 ? (
              <span data-scope="onboarding-card" data-part="step-number" aria-hidden="true">
                {String(number).padStart(2, "0")}
              </span>
            ) : null}
            {title}
          </h1>
          {lead !== undefined ? (
            <div data-scope="onboarding-card" data-part="lead" data-type="body">
              {lead}
            </div>
          ) : null}
        </header>
        <div
          data-scope="onboarding-card"
          data-part="content"
          role={status ? "status" : undefined}
          aria-live={status ? "polite" : undefined}
        >
          {children}
        </div>
        {feedbackLines > 0 ? (
          <div data-scope="onboarding-card" data-part="feedback" data-lines={feedbackLines}>
            {feedback}
          </div>
        ) : null}
        {actions !== undefined ? (
          <div data-scope="onboarding-card" data-part="actions">
            {actions}
          </div>
        ) : null}
      </div>
    </KeptThrough>
  );

  const shared = {
    "data-scope": "onboarding-card",
    "data-part": "root",
    "data-size": size,
    "data-step": step,
    "aria-labelledby": ghost ? undefined : titleId,
    "aria-hidden": ghost ? true : undefined,
    inert: ghost,
    onKeyDown,
  } as const;

  return onSubmit !== undefined ? (
    <form noValidate onSubmit={onSubmit} {...shared}>
      {body}
    </form>
  ) : (
    <section {...shared}>{body}</section>
  );
}
