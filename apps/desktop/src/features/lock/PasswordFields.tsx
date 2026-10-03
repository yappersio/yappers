// The fields that choose a password (test round 1, T30), shared by Settings and onboarding's
// optional step: the new password, a strength hint under it, and the same password again. The hint
// is a hint -- it never blocks a password -- and says what would make it stronger. A password is
// used as typed; the reveal toggles show it while a person checks what they typed.

import { useI18n } from "../../i18n/I18nProvider";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubMeter } from "../../shared/ui/primitive/HubMeter";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { passwordStrength } from "./lockModel";

export interface NewPasswordFieldsProps {
  password: string;
  repeat: string;
  onPasswordChange(value: string): void;
  onRepeatChange(value: string): void;
  /** The repeat differs from the password, once the person is done typing it. */
  mismatch: boolean;
  /** The words for a problem with the password itself (too long, empty), under its field. */
  passwordError?: string | null;
  /** A form's own line under the repeat field (the backend's refusal). */
  repeatError?: string | null;
  disabled?: boolean;
  autoFocus?: boolean;
  onRepeatBlur?(): void;
}

export function NewPasswordFields({
  password,
  repeat,
  onPasswordChange,
  onRepeatChange,
  mismatch,
  passwordError = null,
  repeatError = null,
  disabled = false,
  autoFocus = false,
  onRepeatBlur,
}: NewPasswordFieldsProps) {
  const { messages } = useI18n();
  const text = messages.lock.fields;
  const strength = passwordStrength(password);
  const graded = strength.level === "empty" ? null : strength.level;
  return (
    <>
      <HubField label={text.newLabel} error={passwordError} messageLines={1}>
        <HubSecretField
          value={password}
          revealLabel={text.showPassword}
          autoComplete="new-password"
          autoFocus={autoFocus}
          disabled={disabled}
          onChange={(event) => onPasswordChange(event.target.value)}
        />
      </HubField>
      <div data-scope="app-password" data-part="strength" data-level={strength.level}
        className="hub-has-scope hub-scope-app-password hub-has-part hub-part-strength"
      >
        <HubMeter
          value={strength.ratio}
          label={graded === null ? text.strengthTitle : text.strengthLabel(graded)}
        />
        <p data-scope="app-password" data-part="strength-hint" data-type="caption"
          className="hub-has-scope hub-scope-app-password hub-has-part hub-part-strength-hint"
        >
          {graded === null ? "" : text.strengthHint(graded)}
        </p>
      </div>
      <HubField
        label={text.repeatLabel}
        error={mismatch ? text.mismatch : repeatError}
        messageLines={1}
      >
        <HubSecretField
          value={repeat}
          revealLabel={text.showPassword}
          autoComplete="new-password"
          disabled={disabled}
          onChange={(event) => onRepeatChange(event.target.value)}
          onBlur={onRepeatBlur}
        />
      </HubField>
    </>
  );
}
