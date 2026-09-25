// P9's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Settings UI (`features/settings/*`); P9 extends
// this to the full list (the appearance section's day/night and
// auto-tuned states, the mailbox custom-route error, and so on) once it
// rebuilds these screens.

export const SETTINGS_SCENARIOS = [
  { id: "settings-profile", world: "default", route: "/settings/profile" },
  { id: "settings-appearance", world: "default", route: "/settings/appearance" },
  { id: "settings-language", world: "default", route: "/settings/language" },
  { id: "settings-voice", world: "default", route: "/settings/voice" },
  { id: "settings-mailbox", world: "default", route: "/settings/mailbox" },
  { id: "settings-devices", world: "default", route: "/settings/devices" },
  { id: "settings-about", world: "default", route: "/settings/about" },
];
