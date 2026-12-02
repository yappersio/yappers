// The member's welcome steps (docs/design/space-onboarding.md): welcome, rules, each question, and
// the closing step, in one fixed container whose content swaps, so nothing around it moves. It
// takes the whole stage in place of the channels while a member owes them, and the admin's
// "Preview as a new member" shows the same view in a dialog with nothing written.
//
// Keyboard: focus moves to the step's heading when the step changes, the choices are native radios
// and checkboxes (arrows, Space), Back and Next are buttons, and Escape does nothing here. A
// finish that the Space refused because its steps changed meanwhile starts the steps over from
// the new ones with a note saying so.

import { useEffect, useId, useMemo, useRef, useState } from "react";

import type { ScopedSpaceAvatarSummary } from "../../../bridge/scopedSpacesBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../../shared/ui/primitive/HubCallout";
import { HubCheckbox } from "../../../shared/ui/primitive/HubCheckbox";
import { HubChoiceCards } from "../../../shared/ui/primitive/HubChoiceCards";
import { HubProgress } from "../../../shared/ui/primitive/HubProgress";
import { withUserText } from "../../../shared/ui/primitive/withUserText";
import { ScopedSpaceAvatar } from "../ScopedSpaceAvatar";

import { OnboardingText } from "./OnboardingText";
import {
  acceptAnswers,
  canAdvance,
  freshProgress,
  onboardingSteps,
  toggleAnswer,
  type OnboardingContent,
  type OnboardingProgress,
  type OnboardingStep,
} from "./onboardingModel";
import "./onboarding.css";

/** How a finish ended: it went through, or the Space refused it (`errorCode`, `changed` for a newer onboarding). */
export type OnboardingFinishResult = { ok: true } | { ok: false; errorCode: string; changed: boolean };

export interface SpaceOnboardingViewProps {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  content: OnboardingContent;
  /** Names this version of the steps: a new one starts the member over. */
  identity: string;
  /** Called with the chosen option indices per question; the view shows the outcome. */
  onFinish(answers: number[][]): Promise<OnboardingFinishResult>;
  /** The admin's preview: a banner, nothing saved, the finish closes it. */
  preview?: boolean;
}

export function SpaceOnboardingView({
  spaceId,
  spaceName,
  avatar,
  content,
  identity,
  onFinish,
  preview = false,
}: SpaceOnboardingViewProps) {
  const { messages } = useI18n();
  const text = messages.spaceOnboarding.flow;
  const errors = messages.scopedSpaces;
  const steps = useMemo(() => onboardingSteps(content), [content]);
  const [index, setIndex] = useState(0);
  const [progress, setProgress] = useState<OnboardingProgress>(() => freshProgress(content));
  const [seen, setSeen] = useState(identity);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ tone: "info" | "danger"; message: string } | null>(null);
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement | null>(null);
  const mounted = useRef(false);

  // A newer version of the steps starts the member over from its first step.
  if (seen !== identity) {
    setSeen(identity);
    setIndex(0);
    setProgress(freshProgress(content));
    setNotice({ tone: "info", message: text.changedMeanwhile });
  }

  const step: OnboardingStep = steps[Math.min(index, steps.length - 1)] ?? { kind: "done" };
  const last = index >= steps.length - 1;

  useEffect(() => {
    // The first mount of a preview leaves focus to its dialog.
    if (mounted.current || !preview) heading.current?.focus({ preventScroll: true });
    mounted.current = true;
  }, [index, identity, preview]);

  async function finish() {
    if (busy) return;
    setBusy(true);
    setNotice(null);
    const result = await onFinish(acceptAnswers(content, progress.answers));
    setBusy(false);
    if (!result.ok) {
      setNotice(
        result.changed
          ? { tone: "info", message: text.changedMeanwhile }
          : { tone: "danger", message: text.acceptFailed(errors.errorMessage(result.errorCode)) },
      );
    }
  }

  function goTo(next: number) {
    setNotice(null);
    setIndex(Math.max(0, Math.min(steps.length - 1, next)));
  }

  const advance = canAdvance(step, content, progress);
  const title = titleOf(step, content, text, spaceName);

  return (
    <section
      className="space-onboarding"
      data-scope="space-onboarding"
      data-part="root"
      data-preview={preview ? "" : undefined}
      aria-labelledby={headingId}
    >
      {preview && (
        <p className="space-onboarding-banner" data-type="caption">{text.previewBanner}</p>
      )}
      <header className="space-onboarding-header">
        <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="lg" />
        <span className="space-onboarding-space" data-type="row-title" data-user-text="">{spaceName}</span>
        <span className="space-onboarding-step" data-type="caption" data-numeric="">
          {text.stepOf(Math.min(index + 1, steps.length), steps.length)}
        </span>
        <HubProgress
          className="space-onboarding-progress"
          label={text.progressLabel}
          valueText={text.stepOf(Math.min(index + 1, steps.length), steps.length)}
          value={steps.length === 1 ? 1 : Math.min(index, steps.length - 1) / (steps.length - 1)}
        />
      </header>
      <div className="space-onboarding-body" key={`${identity}:${index}`} data-step={step.kind}>
        <h2
          id={headingId}
          ref={heading}
          tabIndex={-1}
          className="space-onboarding-title"
          data-type="panel-title"
          data-user-text={step.kind === "question" ? "" : undefined}
        >
          {title}
        </h2>
        {step.kind === "welcome" && <OnboardingText text={content.welcome} />}
        {step.kind === "rules" && (
          <>
            <p className="space-onboarding-lead" data-type="caption">{text.rulesLead}</p>
            <ol className="space-onboarding-rules">
              {content.rules.map((rule, position) => (
                <li key={position}><OnboardingText text={rule} /></li>
              ))}
            </ol>
            <HubCheckbox
              checked={progress.rulesAgreed}
              label={text.agree}
              onCheckedChange={(rulesAgreed) => setProgress((before) => ({ ...before, rulesAgreed }))}
            />
          </>
        )}
        {step.kind === "question" && (
          <QuestionChoices
            headingId={headingId}
            content={content}
            question={step.index}
            chosen={progress.answers[step.index] ?? []}
            onChange={(next) =>
              setProgress((before) => ({
                ...before,
                answers: before.answers.map((answer, position) => (position === step.index ? next : answer)),
              }))
            }
          />
        )}
        {step.kind === "done" && <p className="space-onboarding-lead" data-type="body">{text.doneLead}</p>}
        {notice !== null && (
          <HubCallout tone={notice.tone} role={notice.tone === "danger" ? "alert" : "status"}>
            {notice.message}
          </HubCallout>
        )}
      </div>
      <footer className="space-onboarding-footer">
        <HubButton
          type="button"
          variant="ghost"
          disabled={index === 0 || busy}
          className="space-onboarding-back"
          onClick={() => goTo(index - 1)}
        >
          {text.back}
        </HubButton>
        {last ? (
          <HubButton
            type="button"
            variant="primary"
            state={busy ? "busy" : "idle"}
            busyLabel={text.finishing}
            disabled={!advance}
            onClick={() => void finish()}
          >
            {preview ? text.previewClose : text.finish}
          </HubButton>
        ) : (
          <HubButton
            type="button"
            variant="primary"
            disabled={!advance}
            onClick={() => goTo(index + 1)}
          >
            {text.next}
          </HubButton>
        )}
      </footer>
    </section>
  );
}

function titleOf(
  step: OnboardingStep,
  content: OnboardingContent,
  text: ReturnType<typeof useI18n>["messages"]["spaceOnboarding"]["flow"],
  spaceName: string,
) {
  switch (step.kind) {
    case "welcome":
      return withUserText(text.welcomeTitle(spaceName), spaceName);
    case "rules":
      return text.rulesTitle;
    case "question":
      return content.questions[step.index]?.title ?? "";
    case "done":
      return text.doneTitle;
  }
}

/** One question's answers: radio cards for a single choice, checkboxes for several. */
function QuestionChoices({
  headingId,
  content,
  question,
  chosen,
  onChange,
}: {
  headingId: string;
  content: OnboardingContent;
  question: number;
  chosen: readonly number[];
  onChange(next: number[]): void;
}) {
  const { messages } = useI18n();
  const text = messages.spaceOnboarding.flow;
  const definition = content.questions[question];
  if (definition === undefined) return null;
  const hint = definition.multiple
    ? definition.required ? text.pickManyRequired : text.pickManyOptional
    : definition.required ? text.pickOneRequired : text.pickOneOptional;
  return (
    <>
      <p className="space-onboarding-lead" data-type="caption">{hint}</p>
      {definition.multiple ? (
        <div role="group" aria-labelledby={headingId} className="space-onboarding-choices">
          {definition.options.map((option, position) => (
            <HubCheckbox
              key={position}
              checked={chosen.includes(position)}
              label={<span data-user-text="">{option.label}</span>}
              onCheckedChange={() => onChange(toggleAnswer(definition, chosen, position))}
            />
          ))}
        </div>
      ) : (
        <HubChoiceCards
          legend={definition.title}
          labelledBy={headingId}
          variant="compact"
          debounceMs={0}
          value={chosen[0] === undefined ? null : String(chosen[0])}
          options={definition.options.map((option, position) => ({
            value: String(position),
            label: <span data-user-text="">{option.label}</span>,
          }))}
          onValueChange={(value) => onChange(toggleAnswer(definition, chosen, Number(value)))}
        />
      )}
    </>
  );
}
