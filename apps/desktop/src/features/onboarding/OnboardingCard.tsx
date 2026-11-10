// The onboarding card (design-system 10.13): the one card of every
// pre-product screen. A journey card (one with a `step`) is a fixed frame:
// each experience gives every step of the journey the same size and place
// in its own composition (Open Sky's paper sheet beside the tower, Night
// Transit's ink panel, Aperture's sheet on the lens, Horizon's glass over the
// horizon, Pixel City's framed board, Relay's terminal panel beside the
// poster), so moving between steps never moves the frame: only its content
// changes, entering in the experience's motion (`data-motion`: forward, or
// back after the back control). The header (back, wordmark, the progress
// over the journey's path, the title and a lead) and the actions stay in
// place; the content scrolls inside the frame when a window is too short,
// and the reserved feedback area never grows. Startup and recovery cards
// (no `step`) are notices that size to their content. The card carries the
// pack's `Frame` (Horizon's rim, Relay's brackets, Pixel's notches); its
// look is styles/skins/onboarding.css and each experience's
// styles/skins/onboarding-<experience>.css.

import { ArrowLeft } from "lucide-react";
import {
  useEffect,
  useId,
  useRef,
  useState,
  type AnimationEvent,
  type CSSProperties,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubStepper, type HubStepperStep } from "../../shared/ui/primitive/HubStepper";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { BrandBird } from "../../shared/ui/brand/BrandBird";
import { KeptThrough } from "./visual/OnboardingStage";
import { anatomyProps } from "../../shared/ui/anatomy";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useMobileLayer } from "../../mobile/useMobileLayer";
import "../../mobile/MobileOnboarding.css";

/** Which way this device joins (design-system 10.13: Import and Pair replace Account and Backup). */
export type OnboardingPath = "create" | "import" | "pair";

export type OnboardingStep =
  | "experience"
  | "connection-privacy"
  | "chat-mode"
  | "permissions"
  | "account"
  | "password"
  | "backup"
  | "profile"
  | "import"
  | "pair"
  | "ready";

/**
 * The steps of each path. Profile setup is offered only in the create
 * session (an imported or paired account brings its profile), so the import
 * and pair paths show no Profile step. The optional app password (test round
 * 1, T30) is chosen before the account exists, on the create and import paths;
 * a device that pairs with an existing account has no such step.
 */
const PATHS: Readonly<Record<OnboardingPath, readonly OnboardingStep[]>> = {
  create: ["experience", "connection-privacy", "account", "password", "backup", "profile", "ready"],
  import: ["experience", "connection-privacy", "import", "password", "ready"],
  pair: ["experience", "connection-privacy", "pair", "ready"],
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

/** A back control that asked before leaving was answered no: the next card enters forward again. */
export function cancelBackMotion(): void {
  backPending = false;
}

/**
 * Set by the back control just before it leaves, so the card that replaces
 * this one enters from the other side. UI-local: read once by the next card.
 */
let backPending = false;

/** How a journey card enters: forward, back (after the back control), or not at all. */
export type OnboardingCardMotion = "forward" | "back" | "none";

function entranceMotion(journey: boolean, ghost: boolean): OnboardingCardMotion {
  if (!journey || ghost) return "none";
  return backPending ? "back" : "forward";
}

type Catalog = ReturnType<typeof useI18n>["messages"]["onboarding"];

function stepLabel(step: OnboardingStep, copy: Catalog): string {
  switch (step) {
    case "experience":
      return copy.stepExperience;
    case "chat-mode":
      return copy.stepChatMode;
    case "permissions":
      return copy.stepPermissions;
    case "connection-privacy":
      return copy.stepConnectionPrivacy;
    case "account":
      return copy.stepAccount;
    case "password":
      return copy.stepPassword;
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
  mobile = false,
): HubStepperStep[] {
  const steps = mobile ? PATHS[path].flatMap(id => id === "connection-privacy" ? [id, "chat-mode" as const, "permissions" as const] : [id]) : PATHS[path];
  const current = steps.indexOf(step);
  return steps.map((id, index) => ({
    id,
    label: stepLabel(id, copy),
    status: index < current ? "done" : index === current ? "current" : "upcoming",
  }));
}

export interface OnboardingCardProps {
  /** The picker's content box (`lg`) or a form's (`md`); a journey frame keeps one size. */
  size?: "md" | "lg";
  /** The journey step the stepper marks; none for startup and recovery cards. */
  step?: OnboardingStep;
  /** Defaults to the path chosen at Entry. */
  path?: OnboardingPath;
  title: string;
  /** The title's id, for a control inside the card that the title names. */
  titleId?: string;
  /** Keeps the title for assistive technology but not in the visible composition (the lock). */
  titleHidden?: boolean;
  /** The display role (the picker and the welcome, capped at 40 px by the skin) or the page title. */
  titleRole?: "display" | "page-title";
  /** The product mark above the title (the picker's card). */
  wordmark?: boolean;
  lead?: ReactNode;
  /** A display above the header (the lock screen's clock). */
  hero?: ReactNode;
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
  titleHidden = false,
  titleRole = "page-title",
  wordmark = false,
  lead,
  hero,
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
  const steps = step === undefined ? null : stepperSteps(path ?? journeyPath, step, copy, isMobileRuntime());
  const number = steps === null ? 0 : steps.findIndex((row) => row.status === "current") + 1;
  const [motion, setMotion] = useState(() => entranceMotion(steps !== null, ghost));
  useMobileLayer(back !== undefined && !ghost, () => {
    if (back === undefined || back.disabled) return false;
    backPending = true;
    back.onBack();
    return true;
  });

  // The direction is read once, by the card that mounts after the back control.
  useEffect(() => {
    if (!ghost) backPending = false;
  }, [ghost]);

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
      <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "body",
      })} >
        <header {...anatomyProps("header", {
        "data-scope": "onboarding-card",
        "data-part": "header",
      })} >
          {hero !== undefined ? (
            <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "hero",
      })} >
              {hero}
            </div>
          ) : null}
          <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "topline",
      })} >
            {back !== undefined ? (
              <span {...anatomyProps("span", {
        "data-scope": "onboarding-card",
        "data-part": "back",
      })} >
                <HubIconButton
                  size="sm"
                  label={back.label}
                  icon={<ArrowLeft aria-hidden="true" size={18} />}
                  onClick={() => {
                    backPending = true;
                    back.onBack();
                  }}
                  disabled={back.disabled}
                />
              </span>
            ) : null}
            {wordmark && !isMobileRuntime() ? (
              <span {...anatomyProps("span", {
        "data-scope": "onboarding-card",
        "data-part": "wordmark",
      })} >
                {/* Beside the stepper the bird alone, so the steps get the row (test 0.0.1 #100). */}
                {steps === null ? <Wordmark size="md" /> : (
                  <>
                    <BrandBird size={28} />
                    <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
                  </>
                )}
              </span>
            ) : null}
            {steps !== null ? (
              <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "progress",
        "role": "group",
        "aria-label": copy.progressLabel,
      })} >
                <HubStepper steps={steps} />
              </div>
            ) : null}
          </div>
          <h1 ref={titleRef} {...anatomyProps("h1", {
        "id": titleId,
        "tabIndex": -1,
        "data-scope": "onboarding-card",
        "data-part": "title",
        "data-type": titleRole,
        "className": titleHidden ? "hub-visually-hidden" : undefined,
      })} >
            {number > 0 ? (
              <span {...anatomyProps("span", {
        "data-scope": "onboarding-card",
        "data-part": "step-number",
        "aria-hidden": "true",
      })} >
                {String(number).padStart(2, "0")}
              </span>
            ) : null}
            {title}
          </h1>
          {lead !== undefined ? (
            <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "lead",
        "data-type": "body",
      })} >
              {lead}
            </div>
          ) : null}
        </header>
        <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "content",
        "role": status ? "status" : undefined,
        "aria-live": status ? "polite" : undefined,
      })} >
          {children}
        </div>
        {feedbackLines > 0 ? (
          <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "feedback",
        "data-lines": feedbackLines,
      })} >
            {feedback}
          </div>
        ) : null}
        {actions !== undefined ? (
          <div {...anatomyProps("div", {
        "data-scope": "onboarding-card",
        "data-part": "actions",
      })} >
            {actions}
          </div>
        ) : null}
      </div>
    </KeptThrough>
  );

  // The progress geometry (a look may place its markers along an arc or a line).
  const progress =
    steps === null
      ? undefined
      : ({ "--onb-steps": steps.length, "--onb-step": number } as CSSProperties);
  const shared = {
    "data-scope": "onboarding-card",
    "data-part": "root",
    "data-size": size,
    "data-step": step,
    "data-kind": steps === null ? "notice" : "journey",
    "data-motion": motion,
    style: progress,
    "aria-labelledby": ghost ? undefined : titleId,
    "aria-hidden": ghost ? true : undefined,
    inert: ghost,
    onKeyDown,
    // Once the content has entered, the entrance is over: a look switch that moves the body
    // into another pack's Frame (KeptThrough) never replays it.
    onAnimationEnd: (event: AnimationEvent<HTMLElement>) => {
      const target = event.target as HTMLElement;
      if (event.animationName === "onb-enter" && target.dataset.part === "content") {
        setMotion("none");
      }
    },
  } as const;

  return onSubmit !== undefined ? (
    <form {...anatomyProps("form", {
        "noValidate": true,
        "onSubmit": onSubmit,
        ...shared,
      })} >
      {body}
    </form>
  ) : (
    <section {...anatomyProps("section", {
        ...shared,
      })} >{body}</section>
  );
}
