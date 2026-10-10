import { useEffect, useMemo, useState } from "react";

import { scopedPurgePreview, type ScopedPurgeWindow } from "../../bridge/scopedModerationBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";

import type { ScopedBanPurgeChoice } from "./scopedPacingModel";

/**
 * Which of a member's messages a purge deletes (P-MODERATION-SCALE section 2),
 * inside its confirmation: the window, and how many messages it covers on this
 * device ("at least N"), counted again as the window changes. A ban offers
 * "Don't delete any" first. `onChange` hands the confirmation the choice its
 * action runs with.
 */
export function ScopedPurgeChoice({
  spaceId,
  accountId,
  choices,
  initial,
  label,
  onChange,
}: {
  spaceId: string;
  accountId: string;
  choices: readonly ScopedBanPurgeChoice[];
  initial: ScopedBanPurgeChoice;
  label: string;
  onChange(choice: ScopedBanPurgeChoice): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const [choice, setChoice] = useState<ScopedBanPurgeChoice>(initial);
  const [count, setCount] = useState<{ window: ScopedPurgeWindow; line: string } | null>(null);

  useEffect(() => {
    if (choice === "none") return;
    let current = true;
    void scopedPurgePreview(spaceId, accountId, choice).then(
      (preview) => {
        if (current) setCount({ window: choice, line: text.purgeCount(preview.messages, numbers.format(preview.messages)) });
      },
      () => {
        if (current) setCount(null);
      },
    );
    return () => {
      current = false;
    };
  }, [accountId, choice, numbers, spaceId, text]);

  const options: SelectOption[] = choices.map((value) => ({ value, label: text.purgeWindows[value] }));
  const line = choice === "none" ? null : count?.window === choice ? count.line : text.purgeCounting;
  return (
    <div data-scope="space-purge" data-part="root"
      className="hub-has-scope hub-scope-space-purge hub-has-part hub-part-root"
    >
      <HubSelect
        label={label}
        value={choice}
        options={options}
        placeholder={label}
        size="sm"
        onValueChange={(value) => {
          const next = choices.find((candidate) => candidate === value);
          if (next === undefined) return;
          setChoice(next);
          onChange(next);
        }}
      />
      {line !== null && (
        <p data-scope="space-purge" data-part="count" data-type="caption" role="status"
          className="hub-has-scope hub-scope-space-purge hub-has-part hub-part-count"
        >
          {line} {text.modifiedClientNote}
        </p>
      )}
    </div>
  );
}
