import { useState } from "react";

import { SCOPED_TIMEOUT_DURATIONS_MS } from "../../bridge/scopedModerationBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";

/**
 * How long a timeout lasts, inside its confirmation: the six lengths the Space takes. `onChange`
 * hands the confirmation the choice its action runs with.
 */
export function ScopedTimeoutChoice({
  initial,
  onChange,
}: {
  initial: number;
  onChange(durationMs: number): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [choice, setChoice] = useState(initial);
  const options: SelectOption[] = SCOPED_TIMEOUT_DURATIONS_MS.map((value) => ({
    value: String(value),
    label: text.timeoutDuration(value),
  }));
  return (
    <div data-scope="space-purge" data-part="root"
      className="hub-has-scope hub-scope-space-purge hub-has-part hub-part-root"
    >
      <HubSelect
        label={text.timeoutDurationLabel}
        value={String(choice)}
        options={options}
        placeholder={text.timeoutDurationLabel}
        size="sm"
        onValueChange={(value) => {
          const next = SCOPED_TIMEOUT_DURATIONS_MS.find((candidate) => String(candidate) === value);
          if (next === undefined) return;
          setChoice(next);
          onChange(next);
        }}
      />
    </div>
  );
}
