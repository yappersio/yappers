// P2A's scenario catalogue (hub-rebuild-plan.md 6.3): the shell frame with its
// default decor -- title strip, switcher, nav column, stage and context
// column -- the command palette, the shortcuts dialog, the nav drawer with
// the compact voice chip, and the shell's own screens. Steps address
// controls by role and catalog key, so they run in either locale.
//
// Not expressible yet, and left for the step kinds P0 would add: the
// switcher's error item (no world fails the Space list), the overlay context
// column (no route renders a ContextSlot before wave 3), toasts over a
// composer and the window menu (a step cannot press Alt+Space), the route
// error and the account activation screen (momentary).

export const SHELL_SCENARIOS = [
  { id: "shell-home-default", world: "default", route: "/home" },
  {
    id: "shell-command-palette",
    world: "default",
    route: "/home",
    steps: [
      { kind: "click", role: "button", nameKey: "shell.search.label" },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "shell-shortcuts-dialog",
    world: "default",
    route: "/home",
    steps: [
      { kind: "click", role: "button", nameKey: "shell.search.label" },
      { kind: "wait", ms: 300 },
      { kind: "click", role: "option", nameKey: "command.actions.shortcuts.0" },
      { kind: "wait", ms: 700 },
    ],
  },
  { id: "shell-switcher-many", world: "default", route: "/home", crowd: true },
  { id: "shell-switcher-loading", world: "loading", route: "/home" },
  {
    id: "shell-drawer-720",
    world: "voice-connected",
    route: "/home",
    viewports: ["720x600"],
    steps: [
      { kind: "click", role: "button", nameKey: "shell.drawer.open" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "shell-lock-indicators",
    world: "default",
    route: "/home",
    params: { lock: "locked", mirrors: "2", backups: "1", private: "0" },
  },
  { id: "shell-status-offline", world: "offline", route: "/home" },
  { id: "shell-not-found", world: "default", route: "/this-route-does-not-exist" },
  { id: "shell-settings-redirect", world: "default", route: "/settings/unknown-section" },
  { id: "shell-voice-other-route", world: "voice-connected", route: "/people" },
];
