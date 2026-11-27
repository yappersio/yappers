import { useState } from "react";

import { scopedRecentJoins } from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { SCOPED_RAID_WINDOWS_MINUTES } from "./scopedModerationPackModel";
import { useScopedMassDeny } from "./useScopedMassDeny";

/**
 * Space settings > Moderation's raid shortcut, for a holder of `ban`: bans everyone who joined in
 * the last 10 or 30 minutes, an hour or a day. It counts them first and asks once, with that
 * count, before one batch bans them (`useScopedMassDeny`).
 */
export function ScopedRaidControl({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [minutes, setMinutes] = useState(SCOPED_RAID_WINDOWS_MINUTES[0]!);
  const [counting, setCounting] = useState(false);
  const massDeny = useScopedMassDeny(spaceId);

  async function open() {
    if (counting) return;
    setCounting(true);
    try {
      const accountIds = await scopedRecentJoins(spaceId, minutes);
      if (accountIds.length === 0) {
        toast.show({ tone: "info", title: text.raidNone, dedupeKey: `raid:${spaceId}` });
        return;
      }
      massDeny({ action: "ban", accountIds, title: text.raidBanTitle(accountIds.length) });
    } catch (error) {
      toast.show({ tone: "danger", title: text.raidLabel, description: text.errorMessage(commandErrorCode(error)),
        dedupeKey: `raid:${spaceId}` });
    } finally {
      setCounting(false);
    }
  }

  const options: SelectOption[] = SCOPED_RAID_WINDOWS_MINUTES.map((value) => ({
    value: String(value),
    label: text.raidWindow(value),
  }));
  return (
    <div data-scope="space-settings" data-part="setting"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
    >
      <span data-scope="space-settings" data-part="setting-text"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
      >
        <b>{text.raidLabel}</b>
        <span>{text.raidHint}</span>
      </span>
      <HubSelect
        label={text.raidLabel}
        labelVisibility="hidden"
        value={String(minutes)}
        options={options}
        placeholder={text.raidLabel}
        size="sm"
        onValueChange={(next) => {
          const parsed = SCOPED_RAID_WINDOWS_MINUTES.find((choice) => String(choice) === next);
          if (parsed !== undefined) setMinutes(parsed);
        }}
      />
      <HubButton type="button" variant="secondary" size="sm" disabled={counting} onClick={() => void open()}>
        {text.raidAction}
      </HubButton>
    </div>
  );
}
