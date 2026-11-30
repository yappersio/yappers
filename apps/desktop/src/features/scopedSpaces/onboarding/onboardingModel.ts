// Space onboarding as the desktop offers it, pure of React: the member's flow (its steps, when a
// step may be left, the roles the answers give), the admin's draft (its bounds, checked in UTF-8
// bytes, and its field errors), the draft's conversion from and to what the backend holds, and
// which roles an option may hand out.

import {
  SCOPED_ONBOARDING_LABEL_MAX_BYTES,
  SCOPED_ONBOARDING_MAX_OPTIONS,
  SCOPED_ONBOARDING_MAX_QUESTIONS,
  SCOPED_ONBOARDING_MAX_ROLES,
  SCOPED_ONBOARDING_MAX_RULES,
  SCOPED_ONBOARDING_RULE_MAX_BYTES,
  SCOPED_ONBOARDING_TITLE_MAX_BYTES,
  SCOPED_ONBOARDING_WELCOME_MAX_BYTES,
  type ScopedOnboarding,
  type ScopedOnboardingDraft,
  type ScopedOnboardingQuestion,
  type ScopedOnboardingStatus,
} from "../../../bridge/scopedOnboardingBridge";
import type { ScopedPermission } from "../../../bridge/scopedRolesBridge";

// -- the member's flow ---------------------------------------------------------------------------

/** What the flow shows: the welcome, the rules, each question in order, and the closing step. */
export type OnboardingStep =
  | { kind: "welcome" }
  | { kind: "rules" }
  | { kind: "question"; index: number }
  | { kind: "done" };

/** The part of an onboarding the flow reads. */
export type OnboardingContent = Pick<ScopedOnboarding, "welcome" | "rules" | "questions">;

/** What a member has done so far: whether the rules were agreed and, per question, the chosen options. */
export interface OnboardingProgress {
  rulesAgreed: boolean;
  /** `answers[question]` holds the chosen option indices, ascending. */
  answers: readonly (readonly number[])[];
}

/** The steps of `content`, an empty welcome, rules or question list skipped; "done" always closes. */
export function onboardingSteps(content: OnboardingContent): OnboardingStep[] {
  const steps: OnboardingStep[] = [];
  if (content.welcome.trim().length > 0) steps.push({ kind: "welcome" });
  if (content.rules.length > 0) steps.push({ kind: "rules" });
  content.questions.forEach((_, index) => steps.push({ kind: "question", index }));
  steps.push({ kind: "done" });
  return steps;
}

/** A member's progress before it has done anything. */
export function freshProgress(content: OnboardingContent): OnboardingProgress {
  return { rulesAgreed: false, answers: content.questions.map(() => []) };
}

/** Whether the member may move on from `step`: the rules agreed, a required question answered. */
export function canAdvance(
  step: OnboardingStep,
  content: OnboardingContent,
  progress: OnboardingProgress,
): boolean {
  switch (step.kind) {
    case "rules":
      return progress.rulesAgreed;
    case "question": {
      const question = content.questions[step.index];
      if (question === undefined) return false;
      return !question.required || (progress.answers[step.index]?.length ?? 0) > 0;
    }
    case "welcome":
    case "done":
      return true;
  }
}

/** Whether every step of `content` may be left: the flow can be finished. */
export function canFinish(content: OnboardingContent, progress: OnboardingProgress): boolean {
  return onboardingSteps(content).every((step) => canAdvance(step, content, progress));
}

/** `chosen` after the member picks `option`: a single choice replaces it, a multiple one toggles it. */
export function toggleAnswer(
  question: Pick<ScopedOnboardingQuestion, "multiple">,
  chosen: readonly number[],
  option: number,
): number[] {
  if (!question.multiple) return [option];
  const next = chosen.includes(option) ? chosen.filter((index) => index !== option) : [...chosen, option];
  return next.sort((left, right) => left - right);
}

/** The roles the chosen options give, each once, in ascending order (the order the backend takes). */
export function answerRoleIds(
  content: OnboardingContent,
  answers: readonly (readonly number[])[],
): string[] {
  const roles = new Set<string>();
  content.questions.forEach((question, index) => {
    for (const option of answers[index] ?? []) {
      for (const roleId of question.options[option]?.roleIds ?? []) roles.add(roleId);
    }
  });
  return [...roles].sort();
}

/** Whether `status` asks the local member to go through the flow before taking part. */
export function onboardingGate(status: ScopedOnboardingStatus | null): ScopedOnboarding | null {
  return status !== null && status.pending && status.onboarding !== null ? status.onboarding : null;
}

// -- the admin's draft ---------------------------------------------------------------------------

/** The permissions a role may hold and still be handed out by an option (`self-assignable`). */
export const ONBOARDING_OFFERABLE_PERMISSIONS: readonly ScopedPermission[] = [
  "view_channel",
  "send_message",
  "join_voice",
  "speak",
  "add_reactions",
  "attach_files",
  "stream",
  "use_soundboard",
  "create_threads",
  "send_in_threads",
];

/** Whether a role with `permissions` may be handed out by an onboarding option. */
export function roleOfferable(permissions: readonly ScopedPermission[]): boolean {
  return permissions.every((permission) => ONBOARDING_OFFERABLE_PERMISSIONS.includes(permission));
}

/** A draft that turns onboarding on with nothing in it yet. */
export function emptyOnboardingDraft(): ScopedOnboardingDraft {
  return { enabled: false, welcome: "", rules: [], questions: [], askEveryoneAgain: false };
}

/** A new question with one empty option, as the editor adds it. */
export function emptyQuestion(): ScopedOnboardingQuestion {
  return { title: "", multiple: false, required: true, options: [{ label: "", roleIds: [] }] };
}

/** The editor's draft for what the Space holds now; roles the Space no longer has are dropped. */
export function draftOfOnboarding(
  onboarding: ScopedOnboarding | null,
  knownRoleIds: ReadonlySet<string>,
): ScopedOnboardingDraft {
  if (onboarding === null) return emptyOnboardingDraft();
  return {
    enabled: onboarding.enabled,
    welcome: onboarding.welcome,
    rules: [...onboarding.rules],
    questions: onboarding.questions.map((question) => ({
      ...question,
      options: question.options.map((option) => ({
        label: option.label,
        roleIds: option.roleIds.filter((roleId) => knownRoleIds.has(roleId)),
      })),
    })),
    askEveryoneAgain: false,
  };
}

/** The draft as it is saved: texts trimmed, empty rules dropped, each option's roles unique and ascending. */
export function normalizeOnboardingDraft(draft: ScopedOnboardingDraft): ScopedOnboardingDraft {
  return {
    enabled: draft.enabled,
    welcome: draft.welcome.trim(),
    rules: draft.rules.map((rule) => rule.trim()).filter((rule) => rule.length > 0),
    questions: draft.questions.map((question) => ({
      title: question.title.trim(),
      multiple: question.multiple,
      required: question.required,
      options: question.options.map((option) => ({
        label: option.label.trim(),
        roleIds: [...new Set(option.roleIds)].sort(),
      })),
    })),
    askEveryoneAgain: draft.askEveryoneAgain,
  };
}

/** Whether two drafts say the same once normalized (the editor's "unsaved changes"). */
export function sameOnboardingDraft(left: ScopedOnboardingDraft, right: ScopedOnboardingDraft): boolean {
  return JSON.stringify(normalizeOnboardingDraft(left)) === JSON.stringify(normalizeOnboardingDraft(right));
}

export type OnboardingErrorCode =
  | "welcomeTooLong"
  | "tooManyRules"
  | "ruleTooLong"
  | "tooManyQuestions"
  | "titleEmpty"
  | "titleTooLong"
  | "titleNewline"
  | "noOptions"
  | "tooManyOptions"
  | "labelEmpty"
  | "labelTooLong"
  | "labelNewline"
  | "tooManyRoles"
  | "roleNotOfferable";

/**
 * One refused field. `path` names it: `welcome`, `rules`, `rules.2`, `questions`,
 * `questions.0.title`, `questions.0.options`, `questions.0.options.1.label`,
 * `questions.0.options.1.roles` and `roles` (the count over all options).
 */
export interface OnboardingFieldError {
  path: string;
  code: OnboardingErrorCode;
}

const NEWLINE = /[\r\n]/u;

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/**
 * The field errors of `draft` as the backend will judge them (texts trimmed first, empty rules
 * dropped). `offerable` is the ids of the roles an option may hand out; a chosen role outside it
 * is refused. An empty list means the draft may be saved.
 */
export function validateOnboardingDraft(
  draft: ScopedOnboardingDraft,
  offerable: ReadonlySet<string>,
): OnboardingFieldError[] {
  const errors: OnboardingFieldError[] = [];
  const normal = normalizeOnboardingDraft(draft);
  if (bytes(normal.welcome) > SCOPED_ONBOARDING_WELCOME_MAX_BYTES) {
    errors.push({ path: "welcome", code: "welcomeTooLong" });
  }
  if (normal.rules.length > SCOPED_ONBOARDING_MAX_RULES) {
    errors.push({ path: "rules", code: "tooManyRules" });
  }
  // A rule's path is its row in the editor, empty rows included.
  draft.rules.forEach((rule, index) => {
    if (bytes(rule.trim()) > SCOPED_ONBOARDING_RULE_MAX_BYTES) {
      errors.push({ path: `rules.${index}`, code: "ruleTooLong" });
    }
  });
  if (normal.questions.length > SCOPED_ONBOARDING_MAX_QUESTIONS) {
    errors.push({ path: "questions", code: "tooManyQuestions" });
  }
  const roles = new Set<string>();
  normal.questions.forEach((question, q) => {
    const at = `questions.${q}`;
    if (question.title.length === 0) errors.push({ path: `${at}.title`, code: "titleEmpty" });
    else if (NEWLINE.test(question.title)) errors.push({ path: `${at}.title`, code: "titleNewline" });
    else if (bytes(question.title) > SCOPED_ONBOARDING_TITLE_MAX_BYTES) {
      errors.push({ path: `${at}.title`, code: "titleTooLong" });
    }
    if (question.options.length === 0) errors.push({ path: `${at}.options`, code: "noOptions" });
    else if (question.options.length > SCOPED_ONBOARDING_MAX_OPTIONS) {
      errors.push({ path: `${at}.options`, code: "tooManyOptions" });
    }
    question.options.forEach((option, o) => {
      const optionAt = `${at}.options.${o}`;
      if (option.label.length === 0) errors.push({ path: `${optionAt}.label`, code: "labelEmpty" });
      else if (NEWLINE.test(option.label)) errors.push({ path: `${optionAt}.label`, code: "labelNewline" });
      else if (bytes(option.label) > SCOPED_ONBOARDING_LABEL_MAX_BYTES) {
        errors.push({ path: `${optionAt}.label`, code: "labelTooLong" });
      }
      if (option.roleIds.some((roleId) => !offerable.has(roleId))) {
        errors.push({ path: `${optionAt}.roles`, code: "roleNotOfferable" });
      }
      for (const roleId of option.roleIds) roles.add(roleId);
    });
  });
  if (roles.size > SCOPED_ONBOARDING_MAX_ROLES) errors.push({ path: "roles", code: "tooManyRoles" });
  return errors;
}

/** The first error code at `path`, or `null`. */
export function errorAt(errors: readonly OnboardingFieldError[], path: string): OnboardingErrorCode | null {
  return errors.find((error) => error.path === path)?.code ?? null;
}

/** How many distinct roles the draft's options hand out. */
export function distinctRoleCount(draft: ScopedOnboardingDraft): number {
  const roles = new Set<string>();
  for (const question of draft.questions) {
    for (const option of question.options) for (const roleId of option.roleIds) roles.add(roleId);
  }
  return roles.size;
}

/** `list` with the item at `index` moved by `by` places (-1 up, 1 down); unchanged at an edge. */
export function movedItem<T>(list: readonly T[], index: number, by: -1 | 1): T[] {
  const target = index + by;
  if (index < 0 || index >= list.length || target < 0 || target >= list.length) return [...list];
  const next = [...list];
  const [item] = next.splice(index, 1);
  next.splice(target, 0, item as T);
  return next;
}
