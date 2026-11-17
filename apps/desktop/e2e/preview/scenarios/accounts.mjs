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
];
