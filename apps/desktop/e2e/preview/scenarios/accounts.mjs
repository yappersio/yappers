// The account switcher's captures (#156): the menu with two and five
// accounts, the switch status, Settings › Accounts with five accounts, and
// the remove confirmation.

export const ACCOUNTS_SCENARIOS = [
  {
    id: "accounts-menu-two",
    world: "accounts-two",
    route: "/home",
    steps: [{ kind: "click-target", selector: "[data-account-menu-trigger]" }],
  },
  {
    id: "accounts-menu-five",
    world: "accounts-five",
    route: "/home",
    steps: [{ kind: "click-target", selector: "[data-account-menu-trigger]" }],
  },
  {
    id: "accounts-menu-one",
    world: "accounts-one",
    route: "/home",
    steps: [{ kind: "click-target", selector: "[data-account-menu-trigger]" }],
  },
  { id: "accounts-settings-five", world: "accounts-five", route: "/settings/accounts" },
  {
    id: "accounts-remove-confirm",
    world: "accounts-five",
    route: "/settings/accounts",
    steps: [{ kind: "click", role: "button", nameKey: "accounts.remove.ok" }],
  },
  { id: "accounts-switching", world: "accounts-switching", route: "/home" },
  {
    id: "accounts-lock-two",
    world: "accounts-two",
    route: "/home",
    params: { lock: "locked" },
    steps: [
      { kind: "wait-for", selector: "[data-account-switch]" },
      { kind: "click-target", selector: "[data-account-switch]" },
    ],
  },
  {
    id: "accounts-startup-duplicate",
    world: "accounts-duplicate",
    params: { startupError: "account_duplicate_on_device" },
  },
  {
    id: "accounts-startup-other",
    world: "accounts-two",
    params: { startupError: "store_corrupt" },
  },
  {
    id: "accounts-startup-drain",
    world: "accounts-drain-timeout",
    params: { startupError: "account_switch_drain_timeout" },
  },
  { id: "accounts-onboarding-back", world: "accounts-onboarding-added" },
  {
    id: "accounts-picker",
    world: "accounts-picker",
    params: { startupError: "account_no_open" },
  },
  {
    id: "accounts-mobile-sheet",
    world: "accounts-two",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-mobile-account-trigger]" },
      { kind: "click-target", selector: "[data-mobile-account-trigger]" },
    ],
  },
  {
    id: "accounts-mobile-banner",
    world: "accounts-mobile-banner",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-routed-push-banner]" },
    ],
  },
];
