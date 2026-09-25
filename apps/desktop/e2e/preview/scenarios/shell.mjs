// P2A's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's shell (`app/shell/DesktopShell.tsx` and its Dock);
// P2A extends this to the full list (the switcher, the command palette
// surface, the compact drawer, window menu, and so on) once it lands.

export const SHELL_SCENARIOS = [
  { id: "shell-home-default", world: "default", route: "/home" },
  { id: "shell-status-offline", world: "offline", route: "/home" },
  { id: "shell-not-found", world: "default", route: "/this-route-does-not-exist" },
];
