// The one history line every invite accept surface shows (S7): the link
// dialog's control moved here, so the join preview and the direct-message
// invitation card show the same words and the same four choices and the
// dialog keeps no copy of its own.
//
// The choice is local to the device (P-RANGED-HISTORY): the surface holds it,
// and the dialog stores it with `scopedChooseJoinHistory` right before the
// join redeems. A narrow stage (the card at 320 px, the dialog at 375) shows
// the chosen window in one select; a wide one keeps the four segments.

import { useEffect, useState } from "react";

import {
  SCOPED_JOIN_HISTORY_CHOICES,
  type ScopedJoinHistoryChoice,
} from "../../bridge/scopedHistoryBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";

/** What every join form starts on: the 30-day window. */
export const JOIN_HISTORY_DEFAULT: ScopedJoinHistoryChoice = "last_30_days";

/** Below this stage width the four segments would cut their labels. */
const NARROW_QUERY = "(max-width: 479px)";

/** A choice string from either control, refused unless it is one of the four (pure). */
export function joinHistoryChoice(value: string): ScopedJoinHistoryChoice | null {
  return (SCOPED_JOIN_HISTORY_CHOICES as readonly string[]).includes(value)
    ? (value as ScopedJoinHistoryChoice)
    : null;
}

/** Whether the stage is too narrow for four segments (false without a window). */
function useNarrowStage(): boolean {
  const [narrow, setNarrow] = useState(
    () => typeof window !== "undefined" && window.matchMedia(NARROW_QUERY).matches,
  );
  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const query = window.matchMedia(NARROW_QUERY);
    const update = () => setNarrow(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  return narrow;
}

/** The history window a joiner holds the Space from: one labeled row. */
export function JoinHistoryField({
  value,
  onChange,
  phone,
}: {
  value: ScopedJoinHistoryChoice;
  onChange(value: ScopedJoinHistoryChoice): void;
  /** `"select"`: on a phone, one line showing the chosen window (see `HubSegmented`). */
  phone?: "select";
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const narrow = useNarrowStage();
  const options = [
    { value: "last_7_days", label: text.joinHistoryLast7Days },
    { value: "last_30_days", label: text.joinHistoryLast30Days },
    { value: "last_90_days", label: text.joinHistoryLast90Days },
    { value: "all", label: text.joinHistoryAll },
  ];
  const choose = (next: string) => {
    const choice = joinHistoryChoice(next);
    if (choice !== null) onChange(choice);
  };
  return (
    <HubField label={text.joinHistoryLabel}>
      {narrow ? (
        <HubSelect
          label={text.joinHistoryLabel}
          labelVisibility="hidden"
          value={value}
          placeholder={text.joinHistoryLabel}
          options={options}
          onValueChange={choose}
        />
      ) : (
        <HubSegmented phone={phone} value={value} options={options} onValueChange={choose} />
      )}
    </HubField>
  );
}
