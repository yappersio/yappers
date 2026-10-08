import { type KeyboardEvent } from "react";
import { useNavigate } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { NavSlot, StageHeaderSlot, useShellMetrics } from "../../app/shell/RegionSlots";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubNavItem } from "../../shared/ui/primitive/HubNavItem";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  settingsGroupIds,
  settingsSectionsOf,
  type SettingsGroupId,
  type SettingsSectionId,
} from "./settingsSections";

/** The Navigator switches to a Select in the stage header below this width (design-system 10.12.1). */
const WIDE_WIDTHS = new Set(["standard", "wide", "full", "ultra"]);

export function groupLabel(
  group: SettingsGroupId,
  messages: {
    groupAccount: string;
    groupExperience: string;
    groupNetwork: string;
    groupSystem: string;
  },
): string {
  switch (group) {
    case "account":
      return messages.groupAccount;
    case "experience":
      return messages.groupExperience;
    case "network":
      return messages.groupNetwork;
    case "system":
      return messages.groupSystem;
  }
}

export function sectionLabel(
  id: SettingsSectionId,
  messages: {
    sectionProfile: string;
    sectionAppearance: string;
    sectionLanguage: string;
    sectionPrivacy: string;
    sectionContribution: string;
    sectionNetwork: string;
    sectionDevices: string;
    sectionAbout: string;
    sectionVoice: string;
  },
  mailboxSection: string,
  notificationsSection: string,
): string {
  switch (id) {
    case "profile":
      return messages.sectionProfile;
    case "privacy":
      return messages.sectionPrivacy;
    case "appearance":
      return messages.sectionAppearance;
    case "language":
      return messages.sectionLanguage;
    case "voice":
      return messages.sectionVoice;
    case "notifications":
      return notificationsSection;
    case "mailbox":
      return mailboxSection;
    case "contribution":
      return messages.sectionContribution;
    case "network":
      return messages.sectionNetwork;
    case "devices":
      return messages.sectionDevices;
    case "about":
      return messages.sectionAbout;
  }
}

/**
 * Every section the route supports, distinct icons, in four groups
 * (design-system 10.12.1). Wide (the `standard` width class, 1024px, or
 * above): a grouped list in the shell's nav column. Compact: a Select in the
 * stage header, so nothing about the current section is lost, only its
 * presentation.
 */
export function SettingsNavigator({
  accountId,
  activeSection,
}: {
  accountId: string;
  activeSection: SettingsSectionId;
}) {
  const { messages } = useI18n();
  const { width } = useShellMetrics();
  const wide = WIDE_WIDTHS.has(width);
  const label = (id: SettingsSectionId) =>
    sectionLabel(id, messages.settings, messages.mailbox.section, messages.notifications.section);

  if (isMobileRuntime()) return <StageHeaderSlot><span className="mobile-page-title">{label(activeSection)}</span></StageHeaderSlot>;

  return wide ? (
    <NavSlot label={messages.settings.routeTitle}>
      <div data-scope="settings-navigator" data-part="root" onKeyDown={moveNavigatorFocus}
        className="hub-has-scope hub-scope-settings-navigator hub-has-part hub-part-root"
      >
        {settingsGroupIds.map((group) => {
          const groupId = `settings-nav-${group}`;
          return (
            <section
              key={group}
              data-scope="settings-navigator"
              data-part="group"
              aria-labelledby={groupId}
              className="hub-has-scope hub-scope-settings-navigator hub-has-part hub-part-group"
            >
              <h3
                id={groupId}
                data-scope="settings-navigator"
                data-part="group-label"
                data-type="section-label"
                className={
                  "hub-has-scope " +
                  "hub-scope-settings-navigator " +
                  "hub-has-part " +
                  "hub-part-group-label"
                }
              >
                {groupLabel(group, messages.settings)}
              </h3>
              <ul data-scope="settings-navigator" data-part="items"
                className="hub-has-scope hub-scope-settings-navigator hub-has-part hub-part-items"
              >
                {settingsSectionsOf(group).map(({ id, icon: Icon }) => (
                  <li key={id} data-scope="settings-navigator" data-part="item"
                    className={
                      "hub-has-scope " +
                      "hub-scope-settings-navigator " +
                      "hub-has-part " +
                      "hub-part-item"
                    }
                  >
                    <HubNavItem
                      to={`${productRoutePaths.settings}/${id}`}
                      state={productLocationState(accountId)}
                      icon={<Icon aria-hidden="true" size={17} />}
                      label={label(id)}
                      layoutId="settings-nav-selection"
                    />
                  </li>
                ))}
              </ul>
            </section>
          );
        })}
      </div>
    </NavSlot>
  ) : (
    <StageHeaderSlot>
      <CompactNavigator accountId={accountId} activeSection={activeSection} label={label} />
    </StageHeaderSlot>
  );
}

function CompactNavigator({
  accountId,
  activeSection,
  label,
}: {
  accountId: string;
  activeSection: SettingsSectionId;
  label(id: SettingsSectionId): string;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const options: SelectOption[] = settingsGroupIds.flatMap((group) =>
    settingsSectionsOf(group).map(({ id, icon: Icon }) => ({
      value: id,
      label: label(id),
      leading: <Icon aria-hidden="true" size={16} />,
      group: groupLabel(group, messages.settings),
    })),
  );
  return (
    <HubSelect
      label={messages.settings.changeSection}
      labelVisibility="hidden"
      value={activeSection}
      onValueChange={(value) =>
        void navigate(`${productRoutePaths.settings}/${value}`, {
          state: productLocationState(accountId),
        })
      }
      options={options}
      placeholder={label(activeSection)}
    />
  );
}

function moveNavigatorFocus(event: KeyboardEvent<HTMLDivElement>) {
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
  const links = [
    ...event.currentTarget.querySelectorAll<HTMLAnchorElement>("a[href]"),
  ];
  if (links.length === 0) return;
  const current = document.activeElement;
  const currentIndex = links.findIndex((link) => link === current);
  let nextIndex = 0;
  if (event.key === "End") nextIndex = links.length - 1;
  if (event.key === "ArrowUp") {
    nextIndex = currentIndex <= 0 ? links.length - 1 : currentIndex - 1;
  }
  if (event.key === "ArrowDown") {
    nextIndex = currentIndex < 0 || currentIndex === links.length - 1 ? 0 : currentIndex + 1;
  }
  event.preventDefault();
  links[nextIndex]?.focus();
}
