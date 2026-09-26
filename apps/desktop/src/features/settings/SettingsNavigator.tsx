import {
  ChevronDown,
  CircleUserRound,
  Gauge,
  Inbox,
  Info,
  Laptop,
  Mic,
  Network,
  Settings2,
  Shield,
  type LucideIcon,
} from "lucide-react";
import { type KeyboardEvent } from "react";
import { NavLink } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { useDismissableDetails } from "../../shared/ui/interaction/useDismissableDetails";

export const settingsSectionIds = [
  "general",
  "profile",
  "appearance",
  "language",
  "privacy",
  "contribution",
  "voice",
  "mailbox",
  "network",
  "desktop",
  "devices",
  "about",
] as const;

export type SettingsSectionId = (typeof settingsSectionIds)[number];

type VisibleSettingsSectionId = Exclude<
  SettingsSectionId,
  "general" | "language" | "desktop"
>;

type SettingsItem = {
  id: VisibleSettingsSectionId;
  label: string;
  icon: LucideIcon;
};

type SettingsGroup = {
  id: string;
  label: string;
  items: SettingsItem[];
};

export function SettingsNavigator({
  accountId,
  activeSection,
}: {
  accountId: string;
  activeSection: SettingsSectionId;
}) {
  const { messages } = useI18n();
  const compactDetailsRef = useDismissableDetails();
  const groups: SettingsGroup[] = [
      {
        id: "account",
        label: messages.settings.groupAccount,
        items: [
          item(
            "profile",
            messages.settings.sectionProfile,
            CircleUserRound,
          ),
          item(
            "privacy",
            messages.settings.sectionPrivacy,
            Shield,
          ),
        ],
      },
      {
        id: "experience",
        label: messages.settings.groupExperience,
        items: [
          item(
            "appearance",
            messages.settings.sectionAppearance,
            Gauge,
          ),
          item(
            "contribution",
            messages.settings.sectionContribution,
            Gauge,
          ),
          item(
            "voice",
            messages.settings.sectionVoice,
            Mic,
          ),
          item(
            "mailbox",
            messages.mailbox.section,
            Inbox,
          ),
          item(
            "network",
            messages.network.section,
            Network,
          ),
        ],
      },
      {
        id: "system",
        label: messages.settings.groupSystem,
        items: [
          item(
            "devices",
            messages.settings.sectionDevices,
            Laptop,
          ),
          item(
            "about",
            messages.settings.sectionAbout,
            Info,
          ),
        ],
      },
    ];
  const activeLabel =
    groups
      .flatMap((group) => group.items)
      .find((entry) => entry.id === activeSection)?.label ??
    (activeSection === "general"
      ? messages.settings.sectionGeneral
      : activeSection === "desktop"
        ? messages.settings.sectionDesktop
        : messages.settings.languageSectionTitle);
  function closeCompactNavigator() {
    const details = compactDetailsRef.current;
    if (details === null) return;
    details.open = false;
    details.querySelector<HTMLElement>("summary")?.focus();
  }

  return (
    <>
      <nav
        className="settings-navigator settings-navigator-wide"
        aria-label={messages.settings.routeTitle}
      >
        <NavigatorPanel
          accountId={accountId}
          activeSection={activeSection}
          groups={groups}
          idPrefix="settings-wide-group"
        />
      </nav>
      <details
        className="settings-navigator settings-navigator-compact"
        ref={compactDetailsRef}
      >
        <summary aria-label={messages.settings.changeSection}>
          <span>
            <Settings2 aria-hidden="true" size={17} />
            {activeLabel}
          </span>
          <ChevronDown aria-hidden="true" size={17} />
        </summary>
        <nav
          className="settings-navigator-overlay"
          aria-label={messages.settings.routeTitle}
        >
          <NavigatorPanel
            accountId={accountId}
            activeSection={activeSection}
            groups={groups}
            idPrefix="settings-compact-group"
            onActivate={closeCompactNavigator}
          />
        </nav>
      </details>
    </>
  );
}

function NavigatorPanel({
  accountId,
  activeSection,
  groups,
  idPrefix,
  onActivate,
}: {
  accountId: string;
  activeSection: SettingsSectionId;
  groups: SettingsGroup[];
  idPrefix: string;
  onActivate?: () => void;
}) {
  const { messages } = useI18n();
  return (
    <div
      className="settings-navigator-panel"
      onKeyDown={moveNavigatorFocus}
    >
      {groups.map((group) => (
        <section
          className="settings-navigator-group"
          aria-labelledby={`${idPrefix}-${group.id}`}
          key={group.id}
        >
          <h2 id={`${idPrefix}-${group.id}`}>{group.label}</h2>
          <ul>
            {group.items.map(({ id, label, icon: Icon }) => (
              <li key={id}>
                <NavLink
                  to={`${productRoutePaths.settings}/${id}`}
                  state={productLocationState(accountId)}
                  aria-current={activeSection === id ? "page" : undefined}
                  onClick={onActivate}
                >
                  <Icon aria-hidden="true" size={17} />
                  <span>{label}</span>
                </NavLink>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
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
    nextIndex = currentIndex < 0 || currentIndex === links.length - 1
      ? 0
      : currentIndex + 1;
  }
  event.preventDefault();
  links[nextIndex]?.focus();
}

function item(
  id: VisibleSettingsSectionId,
  label: string,
  icon: LucideIcon,
): SettingsItem {
  return {
    id,
    label,
    icon,
  };
}

export function isSettingsSectionId(
  value: string | undefined,
): value is SettingsSectionId {
  return settingsSectionIds.includes(value as SettingsSectionId);
}
