import { useEffect, useRef, useState } from "react";

import {
  scopedSendPacing,
  scopedSetNewMemberWait,
  scopedSetSlowMode,
  scopedSpaceModeration,
} from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";

import { SCOPED_NEW_MEMBER_WAIT_CHOICES, SCOPED_SLOW_MODE_CHOICES } from "./scopedPacingModel";

/**
 * One pacing setting (P-MODERATION-SCALE sections 5 and 6): a labelled choice
 * read from the backend on mount and saved on change, snapping back with the
 * refusal shown below it. An answer for an earlier Space or channel never lands.
 */
function PacingSetting({
  identity,
  label,
  hint,
  choices,
  choiceLabel,
  read,
  save,
}: {
  identity: string;
  label: string;
  hint: string;
  choices: readonly number[];
  choiceLabel(value: number): string;
  read(): Promise<number>;
  save(value: number): Promise<unknown>;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [value, setValue] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const generation = useRef(0);
  const reader = useRef(read);
  reader.current = read;

  useEffect(() => {
    const current = generation.current + 1;
    generation.current = current;
    setValue(null);
    setErrorCode(null);
    void reader.current().then(
      (next) => {
        if (generation.current === current) setValue(next);
      },
      (error: unknown) => {
        if (generation.current === current) setErrorCode(commandErrorCode(error));
      },
    );
  }, [identity]);

  async function choose(next: number) {
    if (saving || next === value) return;
    const current = generation.current;
    const previous = value;
    setValue(next);
    setSaving(true);
    setErrorCode(null);
    try {
      await save(next);
      if (generation.current === current) setSaving(false);
    } catch (error) {
      if (generation.current !== current) return;
      setSaving(false);
      setValue(previous);
      setErrorCode(commandErrorCode(error));
    }
  }

  // A value set elsewhere that this build does not offer still shows as itself.
  const offered = value === null || choices.includes(value) ? choices : [...choices, value];
  const options: SelectOption[] = offered.map((choice) => ({ value: String(choice), label: choiceLabel(choice) }));
  return (
    <div data-scope="space-settings" data-part="setting"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
    >
      <span data-scope="space-settings" data-part="setting-text"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
      >
        <b>{label}</b>
        <span>{hint}</span>
      </span>
      <HubSelect
        label={label}
        labelVisibility="hidden"
        value={value === null ? null : String(value)}
        options={options}
        placeholder={label}
        size="sm"
        disabled={value === null || saving}
        onValueChange={(next) => {
          const parsed = offered.find((choice) => String(choice) === next);
          if (parsed !== undefined) void choose(parsed);
        }}
      />
      {errorCode !== null && (
        <p data-scope="space-settings" data-part="setting-error" data-type="caption" role="alert"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-error"
        >
          {text.settingSaveFailed(text.errorMessage(errorCode))}
        </p>
      )}
    </div>
  );
}

/** The Space's new-member posting wait, for a `manage_space` holder: off, 5, 10 or 30 minutes. */
export function ScopedNewMemberWaitSetting({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <PacingSetting
      identity={spaceId}
      label={text.newMemberWaitLabel}
      hint={text.newMemberWaitHint}
      choices={SCOPED_NEW_MEMBER_WAIT_CHOICES}
      choiceLabel={text.newMemberWaitChoice}
      read={() => scopedSpaceModeration(spaceId).then((moderation) => moderation.newMemberWaitMinutes)}
      save={(minutes) => scopedSetNewMemberWait(spaceId, minutes)}
    />
  );
}

/** A channel's slow mode, for a `manage_channels` holder: off, or 5 seconds to 6 hours. */
export function ScopedSlowModeSetting({ spaceId, channelId }: { spaceId: string; channelId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <PacingSetting
      identity={`${spaceId}:${channelId}`}
      label={text.slowModeLabel}
      hint={text.slowModeHint}
      choices={SCOPED_SLOW_MODE_CHOICES}
      choiceLabel={text.slowModeChoice}
      read={() => scopedSendPacing(spaceId, channelId).then((pacing) => pacing.slowModeSeconds)}
      save={(seconds) => scopedSetSlowMode(spaceId, channelId, seconds)}
    />
  );
}
