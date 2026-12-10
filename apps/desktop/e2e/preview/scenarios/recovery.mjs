// The recovery world's catalogue (design: data-recovery-mode.md, U1). Every screen state is a real
// journal state the preview backend reaches: the offer after a Recover data restart, the scan, an
// import in flight, the finished summary, a failure, the password prompt, a device without the
// account key, and Settings > Storage's old-data list with its due reminder.

export const RECOVERY_SCENARIOS = [
  {
    id: "recovery-startup",
    world: "onboarding",
    params: { startupError: "store_corrupt" },
  },
  {
    id: "recovery-disk-full",
    world: "onboarding",
    params: { startupError: "store_disk_full" },
  },
  {
    id: "recovery-io-failed",
    world: "onboarding",
    params: { startupError: "store_io_failed" },
  },
  {
    id: "recovery-newer-app",
    world: "onboarding",
    params: { startupError: "store_needs_newer_app" },
  },
  {
    id: "recovery-offer",
    world: "onboarding",
    salvage: { autoOffer: true, state: "available" },
    steps: [{ kind: "wait", ms: 300 }],
  },
  {
    id: "recovery-scan",
    world: "onboarding",
    salvage: { autoOffer: true, state: "available" },
    steps: [
      { kind: "click", role: "button", nameKey: "salvage.recover" },
      { kind: "wait-for", selector: '[data-scope="salvage"][data-part="categories"]' },
    ],
  },
  {
    id: "recovery-importing",
    world: "onboarding",
    salvage: { autoOffer: true, state: "scanned", importStepMs: 500 },
    steps: [
      { kind: "click", role: "button", nameKey: "salvage.importSelected" },
      { kind: "wait", ms: 1_100 },
    ],
  },
  {
    id: "recovery-complete",
    world: "default",
    route: "/settings/contribution",
    salvage: { state: "scanned", importStepMs: 50 },
    steps: [
      { kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" },
      { kind: "click", role: "button", nameKey: "settings.oldDataRecover" },
      { kind: "wait-for", selector: '[data-scope="salvage"][data-part="categories"]' },
      { kind: "click", role: "button", nameKey: "salvage.importSelected" },
      { kind: "wait", ms: 1_600 },
    ],
  },
  {
    id: "recovery-noted",
    world: "onboarding",
    salvage: {
      autoOffer: true,
      state: "scanned",
      importStepMs: 50,
      categories: {
        dm_history: {
          note_code: "database_unreadable",
          read: 48_120,
          damaged: 37,
        },
      },
    },
    steps: [
      { kind: "wait-for", selector: '[data-scope="salvage"][data-part="categories"]' },
      { kind: "click", role: "button", nameKey: "salvage.importSelected" },
      { kind: "wait", ms: 1_600 },
      { kind: "scroll", role: "checkbox", nameKey: "salvage.categoryDmHistory" },
    ],
  },
  {
    id: "recovery-failed",
    world: "onboarding",
    salvage: {
      autoOffer: true,
      state: "failed",
      error: "salvage_import_failed",
      categories: {
        keys: { done: true },
        profile: { done: true },
        friends: { done: true },
        blocks: { outcome: "failed" },
        settings: { done: true, outcome: "skipped" },
      },
    },
  },
  {
    id: "recovery-skipped",
    world: "onboarding",
    salvage: { autoOffer: true, state: "skipped" },
  },
  {
    id: "recovery-cancelled",
    world: "onboarding",
    salvage: {
      autoOffer: true,
      state: "cancelled",
      categories: {
        keys: { done: true },
        profile: { done: true },
      },
    },
  },
  {
    id: "recovery-password",
    world: "onboarding",
    salvage: { autoOffer: true, state: "scanned", rootNeedsPassword: true },
  },
  {
    id: "recovery-keys-missing",
    world: "onboarding",
    salvage: { autoOffer: true, state: "scanned", rootReadable: false },
  },
  {
    id: "recovery-keys-missing-account",
    world: "default",
    route: "/settings/contribution",
    salvage: { state: "scanned", rootReadable: false },
    steps: [
      { kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" },
      { kind: "click", role: "button", nameKey: "settings.oldDataRecover" },
      { kind: "wait-for", selector: '[data-scope="salvage"][data-part="categories"]' },
    ],
  },
  {
    id: "recovery-settings",
    world: "default",
    route: "/settings/contribution",
    salvage: {
      state: "completed",
      reminderAtMs: 1,
      categories: {
        keys: { done: true },
        identity: { done: true },
        profile: { done: true },
        friends: { done: true },
        blocks: { done: true },
        spaces: { done: true },
        dm_history: { done: true },
        backup_buddies: { done: true },
        held_copies: { done: true },
        settings: { done: true },
        sent_files: { done: true },
      },
    },
    steps: [{ kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" }],
  },
  {
    id: "recovery-settings-clear",
    world: "default",
    route: "/settings/contribution",
    salvage: { state: "completed", reminderAtMs: null },
    steps: [{ kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" }],
  },
  {
    id: "recovery-settings-found",
    world: "default",
    route: "/settings/contribution",
    salvage: { state: "scanned" },
    steps: [{ kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" }],
  },
  {
    id: "recovery-settings-recover",
    world: "default",
    route: "/settings/contribution",
    salvage: { state: "scanned" },
    steps: [
      { kind: "scroll", role: "region", nameKey: "settings.oldDataTitle" },
      { kind: "click", role: "button", nameKey: "settings.oldDataRecover" },
      { kind: "wait-for", selector: '[data-scope="salvage"][data-part="categories"]' },
    ],
  },
  {
    id: "recovery-reminder-bell",
    world: "default",
    route: "/settings/contribution",
    salvage: {
      state: "completed",
      reminderAtMs: 1,
      categories: {
        keys: { done: true },
        identity: { done: true },
        profile: { done: true },
        friends: { done: true },
        blocks: { done: true },
        spaces: { done: true },
        dm_history: { done: true },
        backup_buddies: { done: true },
        held_copies: { done: true },
        settings: { done: true },
        sent_files: { done: true },
      },
    },
    steps: [
      { kind: "wait", ms: 900 },
      { kind: "click-target", selector: "[data-inbox-bell]" },
      { kind: "wait", ms: 500 },
    ],
  },
];
