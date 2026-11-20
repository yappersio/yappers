// The account slots the switcher fixtures show (#156): one, two, or five
// rows with an attention row, a push-waiting row and a setup row. The open
// row is the preview world's own slot, so the page's bind and storage agree.

import { LOCAL_ACCOUNT_ID } from "./people.mjs";
import { accountId, hexId, minutesAgo, PREVIEW_SLOT } from "../ids.mjs";

function slotFor(label) {
  return hexId(`preview-account-slot:${label}`).slice(0, 16);
}

function row(overrides) {
  return {
    slot: PREVIEW_SLOT,
    label: "",
    displayName: null,
    accountId: null,
    hasAvatar: false,
    active: false,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: minutesAgo(0),
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
    ...overrides,
  };
}

const WORK = slotFor("work");
const MERT = slotFor("mert");
const OLD = slotFor("old");
const TRAVEL = slotFor("travel");

const ACTIVE = row({
  slot: PREVIEW_SLOT,
  label: "Deniz",
  displayName: "Deniz",
  accountId: LOCAL_ACCOUNT_ID,
  active: true,
});

const WORK_ROW = row({
  slot: WORK,
  label: "Work",
  displayName: "Deniz Yılmaz",
  accountId: accountId("work"),
  lastActiveAtMs: minutesAgo(60 * 20),
  whileInactive: "seeder",
});

const FIVE = [
  ACTIVE,
  WORK_ROW,
  row({
    slot: MERT,
    label: "",
    displayName: "Mert",
    accountId: accountId("mert-account"),
    lastActiveAtMs: minutesAgo(60 * 24 * 3),
    pushWaiting: true,
    whileInactive: "off",
    inactiveEligible: false,
    passwordSealed: true,
  }),
  row({
    slot: OLD,
    label: "Old account",
    displayName: "Deniz",
    accountId: accountId("old-account"),
    state: "attention",
    lastFailure: "store_corrupt",
    lastActiveAtMs: minutesAgo(60 * 24 * 40),
  }),
  row({
    slot: TRAVEL,
    label: "",
    displayName: null,
    accountId: null,
    state: "setup",
    lastActiveAtMs: null,
  }),
];

const PICKER = FIVE.map((entry) => ({
  ...entry,
  active: false,
  autoOpen: false,
  unreadCount: 0,
}));
PICKER[1].unreadCount = 3;
PICKER[1].autoOpen = true;
PICKER[2].unreadCount = 12;

const FAILED = (failure) => row({
  slot: PREVIEW_SLOT,
  label: "Deniz",
  displayName: "Deniz",
  accountId: LOCAL_ACCOUNT_ID,
  active: true,
  state: "attention",
  lastFailure: failure,
});

const ADDED_FROM = row({
  slot: WORK,
  label: "Deniz",
  displayName: "Deniz",
  accountId: accountId("work"),
  lastActiveAtMs: minutesAgo(30),
});

const ADDED_EMPTY = row({
  slot: PREVIEW_SLOT,
  label: "",
  displayName: null,
  accountId: null,
  active: true,
  state: "setup",
  lastActiveAtMs: null,
});

/** The account rows for a scenario's world; every other world holds the open one. */
export function accountsFor(scenario) {
  if (scenario === "accounts-one") return [ACTIVE];
  if (scenario === "accounts-two" || scenario === "accounts-switching") {
    return [ACTIVE, WORK_ROW];
  }
  if (scenario === "accounts-five" || scenario === "accounts-mobile-banner") return FIVE;
  if (scenario === "accounts-picker") return PICKER;
  if (scenario === "accounts-duplicate") return [FAILED("account_duplicate_on_device"), WORK_ROW];
  if (scenario === "accounts-drain-timeout") return [FAILED("account_switch_drain_timeout"), WORK_ROW];
  if (scenario === "accounts-onboarding-added") return [ADDED_FROM, ADDED_EMPTY];
  return [ACTIVE];
}

/** The other account a switch fixture names: Work. */
export const WORK_ACCOUNT_SLOT = WORK;
