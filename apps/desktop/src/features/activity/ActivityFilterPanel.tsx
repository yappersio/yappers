import { NavSlot } from "../../app/shell/RegionSlots";
import { useState } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import "../../mobile/MobileActivity.css";
import type { ActivityItemSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import {
  initialActivityFilters,
  type ActivityDirectionFilter,
  type ActivityFilters as ActivityFiltersState,
  type ActivityKindFilter,
  type ActivityStateFilter,
} from "./activityFilters";

const STATES: readonly ActivityItemSnapshot["state"][] = [
  "sent",
  "pending",
  "retrying",
  "received",
  "failed",
  "expired",
  "unavailable",
  "ignored",
  "blocked",
];

/**
 * The Activity route's nav column: Direction, Kind, State and "Needs
 * attention" (design-system 10.16, N). Named `ActivityFilterPanel`, not
 * `ActivityFilters`: that name collides on a case-insensitive filesystem
 * with the frozen `./activityFilters.ts` this component reads.
 */
export function ActivityFilterPanel({
  filters,
  onChange,
}: {
  filters: ActivityFiltersState;
  onChange(next: ActivityFiltersState): void;
}) {
  const { messages } = useI18n();
  const text = messages.activity;
  const [open, setOpen] = useState(false);
  const directionOptions: SelectOption[] = [
    { value: "all", label: text.filterAll },
    { value: "incoming", label: text.filterIncoming },
    { value: "outgoing", label: text.filterOutgoing },
  ];
  const kindOptions: SelectOption[] = [
    { value: "all", label: text.filterAll },
    { value: "delivery", label: text.filterDelivery },
    { value: "friend-control", label: text.filterFriendControl },
  ];
  const stateOptions: SelectOption[] = [
    { value: "all", label: text.filterAll },
    ...STATES.map((state) => ({ value: state, label: text.state(state) })),
  ];
  const cleared =
    filters.direction === initialActivityFilters.direction &&
    filters.kind === initialActivityFilters.kind &&
    filters.state === initialActivityFilters.state &&
    filters.needsAttention === initialActivityFilters.needsAttention;

  const content = (
      <div data-scope="activity-filters" data-part="root" aria-labelledby="activity-filters-title"
        className="hub-has-scope hub-scope-activity-filters hub-has-part hub-part-root"
      >
        <div data-scope="activity-filters" data-part="header"
          className="hub-has-scope hub-scope-activity-filters hub-has-part hub-part-header"
        >
          <h2 id="activity-filters-title" data-scope="activity-filters" data-part="title" data-type="section-label"
            className="hub-has-scope hub-scope-activity-filters hub-has-part hub-part-title"
          >
            {text.filters}
          </h2>
          <HubButton
            type="button"
            variant="link"
            size="xs"
            disabled={cleared}
            onClick={() => onChange(initialActivityFilters)}
          >
            {text.clearFilters}
          </HubButton>
        </div>
        <div data-scope="activity-filters" data-part="fields"
          className="hub-has-scope hub-scope-activity-filters hub-has-part hub-part-fields"
        >
          <HubSelect
            label={text.directionFilter}
            value={filters.direction}
            onValueChange={(value) => onChange({ ...filters, direction: value as ActivityDirectionFilter })}
            options={directionOptions}
            placeholder={text.filterAll}
          />
          <HubSelect
            label={text.kindFilter}
            value={filters.kind}
            onValueChange={(value) => onChange({ ...filters, kind: value as ActivityKindFilter })}
            options={kindOptions}
            placeholder={text.filterAll}
          />
          <HubSelect
            label={text.stateFilter}
            value={filters.state}
            onValueChange={(value) => onChange({ ...filters, state: value as ActivityStateFilter })}
            options={stateOptions}
            placeholder={text.filterAll}
          />
        </div>
        <div data-scope="activity-filters" data-part="actions"
          className="hub-has-scope hub-scope-activity-filters hub-has-part hub-part-actions"
        >
          <HubCheckbox
            checked={filters.needsAttention}
            onCheckedChange={(checked) => onChange({ ...filters, needsAttention: checked })}
            label={text.needsAttention}
          />
        </div>
      </div>
  );
  return isMobileRuntime()
    ? <div className="mobile-activity-filters"><HubDisclosure open={open} onOpenChange={setOpen} trigger={text.filters}>{content}</HubDisclosure></div>
    : <NavSlot label={text.filters}>{content}</NavSlot>;
}
