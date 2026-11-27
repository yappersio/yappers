import { useEffect, useRef, useState } from "react";

import { scopedSetJoinGuard, scopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import {
  SCOPED_JOIN_RATE_JOINS,
  SCOPED_JOIN_RATE_MINUTES,
  joinRateAfter,
} from "./scopedModerationPackModel";

/** The join guard as Space settings holds it: the lockdown and the join rate (both 0 for none). */
interface JoinGuard {
  lockdown: boolean;
  maxJoins: number;
  perMinutes: number;
}

/** One labelled choice in a setting's row, the same row the pacing settings draw. */
function ChoiceRow({
  label,
  hint,
  value,
  choices,
  choiceLabel,
  disabled,
  onChoose,
}: {
  label: string;
  hint?: string;
  value: number;
  choices: readonly number[];
  choiceLabel(value: number): string;
  disabled: boolean;
  onChoose(value: number): void;
}) {
  // A value set elsewhere that this build does not offer still shows as itself.
  const offered = choices.includes(value) ? choices : [...choices, value];
  const options: SelectOption[] = offered.map((choice) => ({ value: String(choice), label: choiceLabel(choice) }));
  return (
    <div data-scope="space-settings" data-part="setting"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
    >
      <span data-scope="space-settings" data-part="setting-text"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
      >
        <b>{label}</b>
        {hint !== undefined && <span>{hint}</span>}
      </span>
      <HubSelect
        label={label}
        labelVisibility="hidden"
        value={String(value)}
        options={options}
        placeholder={label}
        size="sm"
        disabled={disabled}
        onValueChange={(next) => {
          const parsed = offered.find((choice) => String(choice) === next);
          if (parsed !== undefined) onChoose(parsed);
        }}
      />
    </div>
  );
}

/**
 * Space settings > Safety, for a `manage_space` holder (the moderation pack): a lockdown switch --
 * while it is on every new join is refused -- and the join rate, "at most N joins per M minutes",
 * off by default, past which joins wait for approval. Read from the backend on mount, saved on
 * change as one join guard, snapping back with the refusal shown below. An answer for an earlier
 * Space never lands.
 */
export function ScopedSafetySettings({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [guard, setGuard] = useState<JoinGuard | null>(null);
  const [allowed, setAllowed] = useState(true);
  const [saving, setSaving] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const generation = useRef(0);

  useEffect(() => {
    const current = generation.current + 1;
    generation.current = current;
    setGuard(null);
    setErrorCode(null);
    void scopedSpaceModeration(spaceId).then(
      (moderation) => {
        if (generation.current !== current) return;
        setAllowed(moderation.canSetJoinGuard);
        setGuard({
          lockdown: moderation.lockdown,
          maxJoins: moderation.joinMaxJoins,
          perMinutes: moderation.joinPerMinutes,
        });
      },
      (error: unknown) => {
        if (generation.current === current) setErrorCode(commandErrorCode(error));
      },
    );
  }, [spaceId]);

  async function save(next: JoinGuard) {
    if (guard === null || saving) return;
    const current = generation.current;
    const previous = guard;
    setGuard(next);
    setSaving(true);
    setErrorCode(null);
    try {
      await scopedSetJoinGuard(spaceId, next.lockdown, next.maxJoins, next.perMinutes);
      if (generation.current === current) setSaving(false);
    } catch (error) {
      if (generation.current !== current) return;
      setSaving(false);
      setGuard(previous);
      setErrorCode(commandErrorCode(error));
    }
  }

  if (!allowed) return null;
  return (
    <div data-scope="space-settings" data-part="section-body"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
    >
      {guard === null && errorCode === null && <HubSkeleton shape="line" width="long" />}
      {guard !== null && (
        <>
          <HubSwitch
            checked={guard.lockdown}
            busy={saving}
            label={text.lockdownLabel}
            description={text.lockdownHint}
            onCheckedChange={(lockdown) => void save({ ...guard, lockdown })}
          />
          <ChoiceRow
            label={text.joinRateLabel}
            hint={text.joinRateHint}
            value={guard.maxJoins}
            choices={[0, ...SCOPED_JOIN_RATE_JOINS]}
            choiceLabel={text.joinRateChoice}
            disabled={saving}
            onChoose={(maxJoins) => void save({ ...guard, ...joinRateAfter(guard, { maxJoins }) })}
          />
          {guard.maxJoins > 0 && (
            <ChoiceRow
              label={text.joinRateWindowLabel}
              value={guard.perMinutes}
              choices={SCOPED_JOIN_RATE_MINUTES}
              choiceLabel={text.joinRateWindowChoice}
              disabled={saving}
              onChoose={(perMinutes) => void save({ ...guard, ...joinRateAfter(guard, { perMinutes }) })}
            />
          )}
        </>
      )}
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
