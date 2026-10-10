import { useEffect, useMemo, useState } from "react";

import { scopedPrunePreview, scopedPruneContent } from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { SCOPED_PRUNE_AGES, scopedPruneCutoffMs, type ScopedPruneAge } from "./scopedPacingModel";

/** What a prune's confirmation chose: how old, and whether pinned messages stay. */
interface PruneChoice {
  age: ScopedPruneAge;
  keepPinned: boolean;
}

/**
 * The prune's choices inside its confirmation (P-MODERATION-SCALE section 3):
 * the age, whether pinned messages stay (by default they do), and the dry run
 * of what this device holds -- "at least N messages and M attachments, the
 * oldest from D" -- counted again as either changes.
 */
function ScopedPruneChoices({
  spaceId,
  chosen,
}: {
  spaceId: string;
  chosen: { current: PruneChoice };
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const numbers = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);
  const [choice, setChoice] = useState<PruneChoice>(chosen.current);
  const [line, setLine] = useState<{ key: string; text: string } | null>(null);
  const key = `${choice.age}:${choice.keepPinned}`;

  useEffect(() => {
    let current = true;
    const beforeMs = scopedPruneCutoffMs(choice.age, Date.now());
    void scopedPrunePreview(spaceId, null, beforeMs, choice.keepPinned).then(
      (preview) => {
        if (!current) return;
        const counted =
          preview.messages === 0
            ? text.pruneNothing
            : text.pruneCount(
                numbers.format(preview.messages),
                numbers.format(preview.attachments),
                formatDateTime(preview.oldestAtMs, localeTag),
              );
        setLine({ key, text: counted });
      },
      (error: unknown) => {
        if (current) setLine({ key, text: text.errorMessage(commandErrorCode(error)) });
      },
    );
    return () => {
      current = false;
    };
  }, [choice, key, localeTag, numbers, spaceId, text]);

  function update(next: PruneChoice) {
    chosen.current = next;
    setChoice(next);
  }

  const ages: SelectOption[] = SCOPED_PRUNE_AGES.map((age) => ({ value: age, label: text.pruneAges[age] }));
  return (
    <div data-scope="space-prune" data-part="choices"
      className="hub-has-scope hub-scope-space-prune hub-has-part hub-part-choices"
    >
      <HubSelect
        label={text.pruneAgeLabel}
        value={choice.age}
        options={ages}
        placeholder={text.pruneAgeLabel}
        size="sm"
        onValueChange={(value) => {
          const age = SCOPED_PRUNE_AGES.find((candidate) => candidate === value);
          if (age !== undefined) update({ ...choice, age });
        }}
      />
      <HubSwitch
        checked={choice.keepPinned}
        label={text.pruneKeepPinned}
        size="sm"
        onCheckedChange={(keepPinned) => update({ ...choice, keepPinned })}
      />
      <p data-scope="space-prune" data-part="count" data-type="caption" role="status"
        className="hub-has-scope hub-scope-space-prune hub-has-part hub-part-count"
      >
        {line?.key === key ? line.text : text.purgeCounting} {text.modifiedClientNote}
      </p>
    </div>
  );
}

/**
 * Space settings > Moderation's "Old messages" (P-MODERATION-SCALE section 3),
 * for a holder of `manage_channels` and `delete_others_messages`: deletes the
 * messages older than a chosen age in every text channel the reader reads,
 * pinned ones kept by default, after a dry run and the Space's name typed in
 * the confirmation, since it cannot be undone. One record per channel; every
 * device deletes what it holds in the background.
 */
export function ScopedPruneControl({ spaceId, spaceName }: { spaceId: string; spaceName: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();

  function open() {
    const chosen: { current: PruneChoice } = { current: { age: "year", keepPinned: true } };
    void confirm({
      title: text.pruneTitle,
      description: text.pruneDetail,
      details: <ScopedPruneChoices spaceId={spaceId} chosen={chosen} />,
      confirmLabel: text.deleteMessagesConfirm,
      tone: "danger",
      typeToConfirm: { expected: spaceName, prompt: text.pruneTypePrompt(spaceName) },
      action: async () => {
        try {
          const beforeMs = scopedPruneCutoffMs(chosen.current.age, Date.now());
          await scopedPruneContent(spaceId, null, beforeMs, chosen.current.keepPinned);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: text.errorMessage(commandErrorCode(error)) };
        }
      },
    });
  }

  return (
    <div data-scope="space-settings" data-part="setting"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
    >
      <span data-scope="space-settings" data-part="setting-text"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
      >
        <b>{text.pruneHeading}</b>
        <span>{text.pruneHint}</span>
      </span>
      <HubButton type="button" variant="secondary" size="sm" onClick={open}>
        {text.pruneOpen}
      </HubButton>
    </div>
  );
}
