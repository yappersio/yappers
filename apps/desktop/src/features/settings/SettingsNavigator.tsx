import {
  ChevronDown,
  CircleUserRound,
  Gauge,
  Info,
  Laptop,
  MonitorCog,
  Search,
  Settings2,
  Shield,
  type LucideIcon,
} from "lucide-react";
import {
  useMemo,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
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
  "desktop",
  "devices",
  "about",
] as const;

export type SettingsSectionId = (typeof settingsSectionIds)[number];

type VisibleSettingsSectionId = Exclude<SettingsSectionId, "language">;

type SettingsItem = {
  id: VisibleSettingsSectionId;
  label: string;
  searchText: string;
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
  const [query, setQuery] = useState("");
  const compactDetailsRef = useDismissableDetails();
  const groups = useMemo<SettingsGroup[]>(
    () => [
      {
        id: "account",
        label: messages.settings.groupAccount,
        items: [
          item(
            "general",
            messages.settings.sectionGeneral,
            messages.settings.generalDescription,
            Settings2,
          ),
          item(
            "profile",
            messages.settings.sectionProfile,
            messages.settings.profileDescription,
            CircleUserRound,
          ),
          item(
            "privacy",
            messages.settings.sectionPrivacy,
            messages.settings.privacyDescription,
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
            messages.settings.appearanceDescription,
            Gauge,
          ),
          item(
            "contribution",
            messages.settings.sectionContribution,
            messages.settings.contributionDescription,
            Gauge,
          ),
          item(
            "desktop",
            messages.settings.sectionDesktop,
            messages.settings.desktopDescription,
            MonitorCog,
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
            messages.settings.devicesDescription,
            Laptop,
          ),
          item(
            "about",
            messages.settings.sectionAbout,
            messages.settings.aboutDescription,
            Info,
          ),
        ],
      },
    ],
    [messages],
  );
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const visibleGroups = groups
    .map((group) => ({
      ...group,
      items: group.items.filter((entry) =>
        entry.searchText.includes(normalizedQuery),
      ),
    }))
    .filter((group) => group.items.length > 0);
  const activeLabel =
    groups
      .flatMap((group) => group.items)
      .find((entry) => entry.id === activeSection)?.label ??
    messages.settings.languageSectionTitle;
  const panel = (
    <NavigatorPanel
      accountId={accountId}
      activeSection={activeSection}
      query={query}
      groups={visibleGroups}
      onQueryChange={setQuery}
      onActivate={() => {
        if (compactDetailsRef.current !== null) {
          compactDetailsRef.current.open = false;
        }
      }}
    />
  );

  return (
    <>
      <nav
        className="settings-navigator settings-navigator-wide"
        aria-label={messages.settings.routeTitle}
      >
        {panel}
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
          {panel}
        </nav>
      </details>
    </>
  );
}

function NavigatorPanel({
  accountId,
  activeSection,
  query,
  groups,
  onQueryChange,
  onActivate,
}: {
  accountId: string;
  activeSection: SettingsSectionId;
  query: string;
  groups: SettingsGroup[];
  onQueryChange(value: string): void;
  onActivate(): void;
}) {
  const { messages } = useI18n();
  return (
    <div
      className="settings-navigator-panel"
      onKeyDown={moveNavigatorFocus}
    >
      <label className="settings-navigator-search">
        <Search aria-hidden="true" size={16} />
        <span className="hub-visually-hidden">
          {messages.settings.searchSections}
        </span>
        <input
          type="search"
          value={query}
          placeholder={messages.settings.searchSections}
          onChange={(event) => onQueryChange(event.target.value)}
        />
      </label>
      {groups.length === 0 && (
        <p className="settings-navigator-empty" role="status">
          {messages.settings.noSections}
        </p>
      )}
      {groups.map((group) => (
        <section
          className="settings-navigator-group"
          aria-labelledby={`settings-group-${group.id}`}
          key={group.id}
        >
          <h2 id={`settings-group-${group.id}`}>{group.label}</h2>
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
  description: string,
  icon: LucideIcon,
): SettingsItem {
  return {
    id,
    label,
    searchText: `${label} ${description}`.toLocaleLowerCase(),
    icon,
  };
}

export function isSettingsSectionId(
  value: string | undefined,
): value is SettingsSectionId {
  return settingsSectionIds.includes(value as SettingsSectionId);
}
