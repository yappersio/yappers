import { useEffect, useState } from "react";
import { Minus, Plus } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

/** `POLL_QUESTION_CHARS` and `POLL_OPTION_CHARS` (`crates/hub-core/src/direct_message.rs`). */
export const POLL_QUESTION_CHARS = 300;
export const POLL_OPTION_CHARS = 80;
/** `POLL_MIN_OPTIONS` and `POLL_OPTIONS`. */
export const POLL_MIN_OPTIONS = 2;
export const POLL_OPTIONS = 10;

export type PollEndChoice = "none" | "hour" | "day" | "three-days" | "week";

export interface NewPoll {
  question: string;
  options: string[];
  multiple: boolean;
  showVoters: boolean;
  endsAtMs: number | null;
}

const END_MS: Record<Exclude<PollEndChoice, "none">, number> = {
  hour: 60 * 60 * 1000,
  day: 24 * 60 * 60 * 1000,
  "three-days": 3 * 24 * 60 * 60 * 1000,
  week: 7 * 24 * 60 * 60 * 1000,
};

/** Whether a question and options may be sent: every bound the command rechecks. */
export function pollDraftValid(question: string, options: readonly string[]): boolean {
  const trimmed = question.trim();
  if (trimmed.length === 0 || [...question].length > POLL_QUESTION_CHARS) return false;
  if (options.length < POLL_MIN_OPTIONS || options.length > POLL_OPTIONS) return false;
  const seen = new Set<string>();
  for (const option of options) {
    if (option.trim().length === 0 || [...option].length > POLL_OPTION_CHARS) return false;
    if (seen.has(option)) return false;
    seen.add(option);
  }
  return true;
}

/**
 * Polls: the create dialog (a full-height sheet on a phone). Two option rows
 * open, Add option up to ten and remove down to two; Create stays off until
 * every bound holds. It remembers nothing across opens by design.
 */
export function PollCreateDialog({
  open,
  busy = false,
  onClose,
  onCreate,
}: {
  open: boolean;
  busy?: boolean;
  onClose(): void;
  onCreate(poll: NewPoll): Promise<boolean>;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [question, setQuestion] = useState("");
  const [options, setOptions] = useState<string[]>(["", ""]);
  const [multiple, setMultiple] = useState(false);
  const [showVoters, setShowVoters] = useState(true);
  const [end, setEnd] = useState<PollEndChoice>("none");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuestion("");
    setOptions(["", ""]);
    setMultiple(false);
    setShowVoters(true);
    setEnd("none");
    setError(null);
  }, [open]);

  const valid = pollDraftValid(question, options);

  function setOption(index: number, value: string) {
    setOptions((current) => current.map((option, at) => at === index ? value : option));
  }

  async function submit() {
    if (!valid || busy) return;
    const endsAtMs = end === "none" ? null : Date.now() + END_MS[end];
    const ok = await onCreate({
      question: question.trim(),
      options: options.map((option) => option.trim()),
      multiple,
      showVoters,
      endsAtMs,
    });
    if (!ok) setError(text.pollCreateFailed);
  }

  const counter = (used: number, max: number) => text.pollCounter(used, max);

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={text.pollCreate}
      size="md"
      mobilePresentation="page"
      closeLabel={text.pollCreate}
      footer={
        <>
          <HubButton variant="quiet" onClick={onClose} disabled={busy}>
            {text.cancel}
          </HubButton>
          <HubButton
            variant="primary"
            onClick={() => void submit()}
            busy={busy}
            disabled={!valid}
            data-autofocus={valid ? "" : undefined}
          >
            {text.pollCreateAction}
          </HubButton>
        </>
      }
    >
      <div data-scope="poll" data-part="create" className="hub-has-scope hub-scope-poll hub-has-part hub-part-create">
        <HubField
          label={text.pollQuestion}
          counter={counter([...question].length, POLL_QUESTION_CHARS)}
        >
          <HubTextField
            value={question}
            maxLength={POLL_QUESTION_CHARS}
            autoFocus
            onChange={(event) => setQuestion(event.target.value)}
          />
        </HubField>
        <fieldset data-scope="poll" data-part="option-list" className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-list">
          <legend data-type="meta">{text.pollOption}</legend>
          {options.map((option, index) => (
            <div key={index} data-scope="poll" data-part="option-field" className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-field">
              <HubField
                label={`${text.pollOption} ${index + 1}`}
                labelHidden
                counter={counter([...option].length, POLL_OPTION_CHARS)}
              >
                <HubTextField
                  value={option}
                  maxLength={POLL_OPTION_CHARS}
                  onChange={(event) => setOption(index, event.target.value)}
                />
              </HubField>
              {options.length > POLL_MIN_OPTIONS && (
                <HubIconButton
                  label={text.pollRemoveOption}
                  icon={<Minus size={18} aria-hidden="true" />}
                  onClick={() => setOptions((current) => current.filter((_, at) => at !== index))}
                />
              )}
            </div>
          ))}
          {options.length < POLL_OPTIONS && (
            <HubButton
              variant="quiet"
              size="sm"
              icon={<Plus size={16} aria-hidden="true" />}
              onClick={() => setOptions((current) => [...current, ""])}
            >
              {text.pollAddOption}
            </HubButton>
          )}
        </fieldset>
        <HubSegmented
          phone="select"
          label={text.pollOption}
          value={multiple ? "multiple" : "single"}
          onValueChange={(value) => setMultiple(value === "multiple")}
          options={[
            { value: "single", label: text.pollSingleChoice },
            { value: "multiple", label: text.pollMultipleChoice },
          ]}
        />
        <div data-scope="poll" data-part="voters-setting" className="hub-has-scope hub-scope-poll hub-has-part hub-part-voters-setting">
          <HubSwitch
            checked={showVoters}
            onCheckedChange={setShowVoters}
            label={text.pollShowVoters}
            description={showVoters ? undefined : text.pollShowVotersNote}
          />
        </div>
        <HubSegmented
          phone="select"
          label={text.pollNoEnd}
          value={end}
          onValueChange={(value) => setEnd(value as PollEndChoice)}
          options={[
            { value: "none", label: text.pollNoEnd },
            { value: "hour", label: text.pollOneHour },
            { value: "day", label: text.pollOneDay },
            { value: "three-days", label: text.pollThreeDays },
            { value: "week", label: text.pollOneWeek },
          ]}
        />
        {error !== null && (
          <p role="alert" data-type="caption" data-tone="danger">{error}</p>
        )}
      </div>
    </HubDialog>
  );
}
