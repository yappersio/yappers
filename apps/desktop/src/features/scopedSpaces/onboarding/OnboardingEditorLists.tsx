// The rule list and the question cards of the onboarding editor (Space settings > Onboarding). Both
// are controlled: they edit the draft they are given and say nothing of saving. Every row's
// controls are real buttons (move up and down, remove), so the order is reachable by keyboard;
// after a move the focus stays on the button that was pressed.

import { ChevronDown, ChevronUp, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import {
  SCOPED_ONBOARDING_MAX_OPTIONS,
  SCOPED_ONBOARDING_MAX_QUESTIONS,
  SCOPED_ONBOARDING_MAX_RULES,
  type ScopedOnboardingDraft,
  type ScopedOnboardingQuestion,
} from "../../../bridge/scopedOnboardingBridge";
import type { ScopedRoleSummary } from "../../../bridge/scopedRolesBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../../shared/ui/primitive/HubCheckbox";
import { HubSegmented } from "../../../shared/ui/primitive/HubSegmented";
import { HubSwitch } from "../../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import {
  emptyQuestion,
  errorAt,
  movedItem,
  roleOfferable,
  type OnboardingFieldError,
} from "./onboardingModel";

interface EditorProps {
  draft: ScopedOnboardingDraft;
  errors: readonly OnboardingFieldError[];
  /** Whether the errors show (after a first refused save). */
  showErrors: boolean;
  onChange(next: ScopedOnboardingDraft): void;
  /** The control that should take the focus once the change has rendered. */
  onFocusRequest(key: string): void;
}

function FieldError({
  path,
  errors,
  show,
  focusKey,
}: {
  path: string;
  errors: readonly OnboardingFieldError[];
  show: boolean;
  /** Makes the message a focus target the editor can move to (a refused save). */
  focusKey?: string;
}) {
  const { messages } = useI18n();
  const code = show ? errorAt(errors, path) : null;
  if (code === null) return null;
  return (
    <p
      className="space-onboarding-error"
      data-type="caption"
      role="alert"
      tabIndex={focusKey === undefined ? undefined : -1}
      data-onb-focus={focusKey}
    >
      {messages.spaceOnboarding.errors[code]}
    </p>
  );
}

/** The rules, in the order a member reads them. */
export function OnboardingRulesEditor({ draft, errors, showErrors, onChange, onFocusRequest }: EditorProps) {
  const { messages } = useI18n();
  const text = messages.spaceOnboarding;
  const rules = draft.rules;
  const set = (next: string[]) => onChange({ ...draft, rules: next });
  return (
    <section className="space-onboarding-group" aria-labelledby="space-onboarding-rules-title">
      <div className="space-onboarding-group-text">
        <h4 id="space-onboarding-rules-title" data-type="row-title">{text.rulesTitle}</h4>
        <p data-type="caption">{text.rulesHint}</p>
      </div>
      <FieldError path="rules" errors={errors} show={showErrors} />
      {rules.length > 0 && (
        <ol className="space-onboarding-rows">
          {rules.map((rule, index) => {
            const number = index + 1;
            const error = showErrors && errorAt(errors, `rules.${index}`) !== null;
            return (
              <li key={index} className="space-onboarding-row">
                <span className="space-onboarding-number" data-type="caption" data-numeric="" aria-hidden="true">{number}</span>
                <div className="space-onboarding-row-field">
                  <HubTextField
                    size="sm"
                    value={rule}
                    placeholder={text.rulePlaceholder}
                    aria-label={text.ruleLabel(number)}
                    aria-invalid={error ? true : undefined}
                    data-onb-focus={`rule-field-${index}`}
                    onChange={(event) => set(rules.map((value, at) => (at === index ? event.target.value : value)))}
                  />
                  <FieldError path={`rules.${index}`} errors={errors} show={showErrors} />
                </div>
                <div className="space-onboarding-row-actions">
                  <HubIconButton
                    label={text.ruleMoveUp(number)}
                    size="sm"
                    icon={<ChevronUp aria-hidden="true" size={14} />}
                    disabled={index === 0}
                    data-onb-focus={`rule-up-${index}`}
                    onClick={() => {
                      set(movedItem(rules, index, -1));
                      onFocusRequest(`rule-up-${index - 1}`);
                    }}
                  />
                  <HubIconButton
                    label={text.ruleMoveDown(number)}
                    size="sm"
                    icon={<ChevronDown aria-hidden="true" size={14} />}
                    disabled={index === rules.length - 1}
                    data-onb-focus={`rule-down-${index}`}
                    onClick={() => {
                      set(movedItem(rules, index, 1));
                      onFocusRequest(`rule-down-${index + 1}`);
                    }}
                  />
                  <HubIconButton
                    label={text.ruleRemove(number)}
                    size="sm"
                    tone="danger"
                    icon={<Trash2 aria-hidden="true" size={14} />}
                    onClick={() => {
                      set(rules.filter((_, at) => at !== index));
                      onFocusRequest("rule-add");
                    }}
                  />
                </div>
              </li>
            );
          })}
        </ol>
      )}
      <div>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<Plus aria-hidden="true" size={14} />}
          disabled={rules.length >= SCOPED_ONBOARDING_MAX_RULES}
          data-onb-focus="rule-add"
          onClick={() => {
            set([...rules, ""]);
            onFocusRequest(`rule-field-${rules.length}`);
          }}
        >
          {text.ruleAdd}
        </HubButton>
      </div>
    </section>
  );
}

/** The questions, each with its answers and the roles an answer gives. */
export function OnboardingQuestionsEditor({
  draft,
  errors,
  showErrors,
  roles,
  onChange,
  onFocusRequest,
}: EditorProps & { roles: readonly ScopedRoleSummary[] }) {
  const { messages } = useI18n();
  const text = messages.spaceOnboarding;
  const questions = draft.questions;
  // The answer whose role list is open, as "question.option".
  const [openRoles, setOpenRoles] = useState<string | null>(null);
  const set = (next: ScopedOnboardingQuestion[]) => {
    setOpenRoles(null);
    onChange({ ...draft, questions: next });
  };
  const patch = (index: number, change: Partial<ScopedOnboardingQuestion>) =>
    onChange({
      ...draft,
      questions: questions.map((question, at) => (at === index ? { ...question, ...change } : question)),
    });
  return (
    <section className="space-onboarding-group" aria-labelledby="space-onboarding-questions-title">
      <div className="space-onboarding-group-text">
        <h4 id="space-onboarding-questions-title" data-type="row-title">{text.questionsTitle}</h4>
        <p data-type="caption">{text.questionsHint}</p>
      </div>
      <FieldError path="questions" errors={errors} show={showErrors} />
      <FieldError path="roles" errors={errors} show={showErrors} />
      {questions.length > 0 && (
        <ol className="space-onboarding-cards">
          {questions.map((question, q) => {
            const number = q + 1;
            const titleError = showErrors && errorAt(errors, `questions.${q}.title`) !== null;
            return (
              <li key={q} className="space-onboarding-card">
                <div className="space-onboarding-row">
                  <div className="space-onboarding-row-field">
                    <HubTextField
                      size="sm"
                      value={question.title}
                      placeholder={text.questionPlaceholder}
                      aria-label={text.questionLabel(number)}
                      aria-invalid={titleError ? true : undefined}
                      data-onb-focus={`question-field-${q}`}
                      onChange={(event) => patch(q, { title: event.target.value })}
                    />
                    <FieldError path={`questions.${q}.title`} errors={errors} show={showErrors} />
                  </div>
                  <div className="space-onboarding-row-actions">
                    <HubIconButton
                      label={text.questionMoveUp(number)}
                      size="sm"
                      icon={<ChevronUp aria-hidden="true" size={14} />}
                      disabled={q === 0}
                      data-onb-focus={`question-up-${q}`}
                      onClick={() => {
                        set(movedItem(questions, q, -1));
                        onFocusRequest(`question-up-${q - 1}`);
                      }}
                    />
                    <HubIconButton
                      label={text.questionMoveDown(number)}
                      size="sm"
                      icon={<ChevronDown aria-hidden="true" size={14} />}
                      disabled={q === questions.length - 1}
                      data-onb-focus={`question-down-${q}`}
                      onClick={() => {
                        set(movedItem(questions, q, 1));
                        onFocusRequest(`question-down-${q + 1}`);
                      }}
                    />
                    <HubIconButton
                      label={text.questionRemove(number)}
                      size="sm"
                      tone="danger"
                      icon={<Trash2 aria-hidden="true" size={14} />}
                      onClick={() => {
                        set(questions.filter((_, at) => at !== q));
                        onFocusRequest("question-add");
                      }}
                    />
                  </div>
                </div>
                <div className="space-onboarding-card-controls">
                  <HubSegmented
                    label={text.modeLabel(number)}
                    phone="select"
                    value={question.multiple ? "multiple" : "single"}
                    options={[
                      { value: "single", label: text.modeSingle },
                      { value: "multiple", label: text.modeMultiple },
                    ]}
                    onValueChange={(value) => patch(q, { multiple: value === "multiple" })}
                  />
                  <HubSwitch
                    size="sm"
                    checked={question.required}
                    label={text.requiredLabel}
                    description={text.requiredHint}
                    onCheckedChange={(required) => patch(q, { required })}
                  />
                </div>
                <FieldError path={`questions.${q}.options`} errors={errors} show={showErrors} />
                <ul className="space-onboarding-rows">
                  {question.options.map((option, o) => {
                    const key = `${q}.${o}`;
                    const labelError = showErrors && errorAt(errors, `questions.${q}.options.${o}.label`) !== null;
                    const open = openRoles === key;
                    return (
                      <li key={o} className="space-onboarding-option">
                        <div className="space-onboarding-row">
                          <div className="space-onboarding-row-field">
                            <HubTextField
                              size="sm"
                              value={option.label}
                              placeholder={text.optionPlaceholder}
                              aria-label={text.optionLabel(number, o + 1)}
                              aria-invalid={labelError ? true : undefined}
                              data-onb-focus={`option-field-${q}-${o}`}
                              onChange={(event) =>
                                patch(q, {
                                  options: question.options.map((value, at) =>
                                    at === o ? { ...value, label: event.target.value } : value,
                                  ),
                                })
                              }
                            />
                            <FieldError path={`questions.${q}.options.${o}.label`} errors={errors} show={showErrors} />
                          </div>
                          <div className="space-onboarding-row-actions">
                            <HubButton
                              type="button"
                              variant="secondary"
                              size="sm"
                              aria-expanded={open}
                              aria-label={`${text.rolesPanel(number, o + 1)}: ${text.rolesButton(option.roleIds.length)}`}
                              onClick={() => setOpenRoles(open ? null : key)}
                            >
                              {text.rolesButton(option.roleIds.length)}
                            </HubButton>
                            <HubIconButton
                              label={text.optionRemove(number, o + 1)}
                              size="sm"
                              tone="danger"
                              icon={<Trash2 aria-hidden="true" size={14} />}
                              disabled={question.options.length <= 1}
                              onClick={() => {
                                set(
                                  questions.map((value, at) =>
                                    at === q ? { ...value, options: value.options.filter((_, i) => i !== o) } : value,
                                  ),
                                );
                                onFocusRequest(`option-add-${q}`);
                              }}
                            />
                          </div>
                        </div>
                        {open && (
                          <div
                            role="group"
                            aria-label={text.rolesPanel(number, o + 1)}
                            className="space-onboarding-roles"
                          >
                            {roles.length === 0 && <p data-type="caption">{text.rolesEmpty}</p>}
                            {roles.map((role) => {
                              const offerable = roleOfferable(role.permissions);
                              return (
                                <HubCheckbox
                                  key={role.roleId}
                                  checked={option.roleIds.includes(role.roleId)}
                                  disabled={!offerable && !option.roleIds.includes(role.roleId)}
                                  label={<span data-user-text="">{role.name}</span>}
                                  description={offerable ? undefined : text.roleUnavailable}
                                  onCheckedChange={(checked) =>
                                    patch(q, {
                                      options: question.options.map((value, at) =>
                                        at === o
                                          ? {
                                              ...value,
                                              roleIds: checked
                                                ? [...value.roleIds, role.roleId]
                                                : value.roleIds.filter((id) => id !== role.roleId),
                                            }
                                          : value,
                                      ),
                                    })
                                  }
                                />
                              );
                            })}
                          </div>
                        )}
                        <FieldError path={`questions.${q}.options.${o}.roles`} errors={errors} show focusKey={`warn-${q}-${o}`} />
                      </li>
                    );
                  })}
                </ul>
                <div>
                  <HubButton
                    type="button"
                    variant="ghost"
                    size="sm"
                    icon={<Plus aria-hidden="true" size={14} />}
                    disabled={question.options.length >= SCOPED_ONBOARDING_MAX_OPTIONS}
                    data-onb-focus={`option-add-${q}`}
                    onClick={() => {
                      patch(q, { options: [...question.options, { label: "", roleIds: [] }] });
                      onFocusRequest(`option-field-${q}-${question.options.length}`);
                    }}
                  >
                    {text.optionAdd}
                  </HubButton>
                </div>
              </li>
            );
          })}
        </ol>
      )}
      <div>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<Plus aria-hidden="true" size={14} />}
          disabled={questions.length >= SCOPED_ONBOARDING_MAX_QUESTIONS}
          data-onb-focus="question-add"
          onClick={() => {
            set([...questions, emptyQuestion()]);
            onFocusRequest(`question-field-${questions.length}`);
          }}
        >
          {text.questionAdd}
        </HubButton>
      </div>
    </section>
  );
}
