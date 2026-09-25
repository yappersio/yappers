// Catalog of the shared primitives (design-system 6.5): accessible names and
// templates every primitive shares ("Show password", "Increase", "n
// results"), fed to components as props -- components never import this
// catalog themselves, callers do. Owned by P1B. Component-specific and
// feature-specific strings stay in their own feature catalogs or, for a
// gallery page's own fixture copy, live locally in that gallery file.

export const uiMessages = {
  field: {
    optional: "Optional",
  },
  secretField: {
    reveal: "Show words",
  },
  numberField: {
    decrement: "Decrease",
    increment: "Increase",
    range: (min: number, max: number) => `Between ${min} and ${max}`,
  },
  searchField: {
    clear: "Clear search",
    resultCount: (count: number) => (count === 1 ? "1 result" : `${count} results`),
  },
  copyField: {
    copy: "Copy",
    copied: "Copied",
    failed: "Could not copy. Select the text and copy it instead.",
  },
  fileTrigger: {
    choose: "Choose file",
  },
  tabs: {
    close: (label: string) => `Close ${label}`,
  },
  shortcutRecorder: {
    record: "Change shortcut",
    listening: "Press a key or combination. Esc cancels.",
    clear: "Clear shortcut",
    reserved: "That combination is reserved.",
  },
  disclosure: {
    expand: "Expand",
    collapse: "Collapse",
  },
  divider: {
    today: "Today",
  },
  toolbar: {
    messageActions: "Message actions",
  },
  liveRegion: {
    loading: "Loading",
  },
} as const;
