// Types for index.mjs, the preview harness's public surface, so the
// dev-only preview entry and its tests type-check under the project's strict
// settings without `allowJs`.

import type {
  ActivityItemSnapshot,
  AppSnapshot,
  ContentProviderActivitySnapshot,
} from "../../src/bridge/backend";
import type { AccountSlotEntry } from "../../src/bridge/accountsBridge";
import type { PreviewStep } from "../../src/dev/previewControls";
import type { PlaceRef } from "../../src/state/appearance/spaceArtStore";
import type { ScreenShareControls } from "./screen-share-backend.mjs";

export type PreviewScenarioName =
  | "default"
  | "content-landmarks"
  | "content-people"
  | "downloads"
  | "startup-optimizing"
  | "restore-local-retrying"
  | "restore-local-paused"
  | "voice-connected"
  | "voice-reconnecting"
  | "voice-paths"
  | "voice-ptt-transmitting"
  | "empty"
  | "new-space"
  | "accounts-one"
  | "accounts-two"
  | "accounts-five"
  | "accounts-switching"
  | "accounts-picker"
  | "loading"
  | "error"
  | "onboarding"
  | "offline"
  | "network-starting"
  | "network-cold-start"
  | "startup"
  | "syncing-space"
  | "link-map-mixed"
  | "link-map-alone"
  | "link-map-crowd"
  | "link-map-voice"
  | "screen-share-away"
  | "screen-share-voice"
  | "screen-share-privacy"
  | "screen-share-unsupported"
  | "screen-share-native"
  | "screen-share-native-denied"
  | "screen-share-dm"
  | "message-body"
  | "dm-update-required"
  | "dm-edited"
  | "space-several-typing"
  | "space-file-waiting"
  | "ownership-offer-owner"
  | "ownership-offer-heir"
  | "ownership-accepted"
  | "ownership-declined"
  // The six concept-mockup worlds (docs/design/mockups, fixtures/mockups.mjs):
  // never a bare `?scenario=`, only ever reached through a mockup-<exp>-chat
  // or mockup-<exp>-voice catalogue entry's own `world` field.
  | "mockup-sky"
  | "mockup-night"
  | "mockup-lens"
  | "mockup-horizon"
  | "mockup-pixel"
  | "mockup-relay"
  | "mockup-terminal";

/** Every scenario with a one-line description. */
export const PREVIEW_SCENARIOS: Readonly<Record<PreviewScenarioName, string>>;
export const PREVIEW_SCENARIO_NAMES: readonly PreviewScenarioName[];

/** `name` when it names a scenario, else `"default"`. */
export function resolvePreviewScenario(name: string | null): PreviewScenarioName;

/** The fixtures' "now", where the preview's anchored clock starts. */
export const BASE_TIME_MS: number;
/** The preview world's one account slot. */
export const PREVIEW_SLOT: string;
/** The second account's slot in the `accounts-*` worlds. */
export const WORK_ACCOUNT_SLOT: string;
/** `key` in the preview account's part of browser storage (`a.<slot>.<key>`). */
export function previewAccountKey(key: string): string;

/** What the preview backends start from for one scenario (opaque past these fields). */
export interface PreviewWorld {
  readonly scenario: PreviewScenarioName;
  /** The product route the scenario opens when the URL names none. */
  readonly defaultRoute: string | null;
  /** How long every read waits before it answers. */
  readonly delayMs: number;
  /** Whether the app snapshot is held back for good (the `startup` scenario). */
  readonly holdSnapshot: boolean;
  readonly offline: boolean;
  /** `space-file-waiting`: no holder of a Space file is online, so every download waits for one. */
  readonly holdersOffline: boolean;
  /** The network is not running yet (C27): short codes are refused while this holds. */
  networkStarting: boolean;
  /** `network-cold-start`: when the stopped first snapshot's network runs, else `null`. */
  readonly networkReadyAfterMs: number | null;
  readonly snapshot: AppSnapshot;
  /** The account slots the switcher lists; the open row is the world's own slot. */
  readonly accounts: readonly AccountSlotEntry[];
  /** The Settings › Accounts light-mode switch the backend really changes. */
  keepInactiveConnected: boolean;
  /** The profile photos the world holds (test round 1, T9): PNG bytes as base64 and the profile revision they came with, by account id. */
  readonly photos: Readonly<Record<string, { revision: number; base64: string }>>;
  /** The recovery job's starting state, or `null` when the world has no old data. */
  readonly salvage: SalvageWorld | null;
}

/** The recovery job's fixture (`salvage-backend.mjs`): every field is a screen state. */
export interface SalvageWorld {
  /** Sets the one-start recovery offer flag before the app mounts. */
  readonly autoOffer?: boolean;
  readonly state?:
    | "unavailable"
    | "available"
    | "scanned"
    | "importing"
    | "completed"
    | "skipped"
    | "cancelled"
    | "failed";
  readonly rootReadable?: boolean;
  readonly rootNeedsPassword?: boolean;
  readonly deviceReadable?: boolean;
  readonly accountReadable?: boolean;
  readonly error?: string | null;
  readonly reminderAtMs?: number | null;
  readonly importStepMs?: number;
  readonly scanDelayMs?: number;
  readonly failCode?: string | null;
  /** The one accepted old app password; absent accepts any non-empty one. */
  readonly password?: string | null;
  readonly categories?: Readonly<Record<string, Record<string, unknown>>>;
  readonly oldData?: readonly {
    readonly name: string;
    readonly path: string;
    readonly bytes: number;
    readonly modifiedMs: number;
    readonly hasDatabase: boolean;
    readonly hasVault: boolean;
  }[];
}

export function buildPreviewWorld(
  scenario: PreviewScenarioName,
  options?: {
    delayMs?: number;
    crowd?: boolean;
    voiceIdle?: boolean;
    salvage?: SalvageWorld;
  },
): PreviewWorld;

/** What the shared mock hands a fallback backend, plus `schedule` in a browser. */
export interface PreviewHost {
  emit(event: string, payload: unknown): void;
  revision(): number;
  accountId(): string | null;
  deviceId(): string | null;
  /** Runs `callback` later; without it, effects that land later land at once. */
  schedule?(callback: () => void, delayMs: number): void;
}

export interface PreviewCommandBackend {
  handles(command: string): boolean;
  /** Answers like the Tauri command would, or rejects with `{ code }`. */
  invoke(command: string, args?: unknown): Promise<unknown>;
}

export interface ScopedPreviewBackend extends PreviewCommandBackend {
  groups: { ring(groupId: string): void };
  /** Moves the voice speaking set, and the Night mockup's scripted typist, on one frame. */
  tick(): void;
  /** From the console: a scripted streamer stops or starts, a notice arrives, a watch ends. */
  readonly screenShare: ScreenShareControls;
}

export function createScopedBackend(world: PreviewWorld, host: PreviewHost): ScopedPreviewBackend;

/** The recovery job over one mutable journal (`salvage-backend.mjs`). */
export function createSalvageBackend(world: PreviewWorld): PreviewCommandBackend;

/** The five sync status preview states. */
export const SYNC_PREVIEW_STATES: readonly SyncPreviewState[];
export type SyncPreviewState = "idle" | "syncing" | "offline" | "uploading" | "call";

/** The sync status mock (`sync-status-backend.mjs`): one DTO per state. */
export interface SyncStatusPreviewBackend {
  status(): unknown;
  set(state: SyncPreviewState): void;
  current(): SyncPreviewState;
}

export function createSyncStatusBackend(options: {
  emit(event: string, payload: unknown): void;
  state?: string;
}): SyncStatusPreviewBackend;

/**
 * The direct-message backend's own delivery-tick control surface --
 * `window.__HUB_TEST__`'s two activity-stepping methods (the same object
 * `installTauriMock` returns, `product-shell-mock.mjs`), threaded in from
 * `install-preview.mjs`'s real preview boot. Optional: a caller with no use
 * for delivery ticks (e.g. a test) can build the backend without one, and a
 * send there still lands in history correctly, just without a stepped tick.
 */
export interface DirectMessageDeliveryMock {
  setActivity(
    items: readonly ActivityItemSnapshot[],
    providerItems: readonly ContentProviderActivitySnapshot[],
    revision: number,
  ): void;
  emitStateChanged(revision: number): void;
}

export function createDirectMessageBackend(
  world: PreviewWorld,
  host: PreviewHost,
  mock?: DirectMessageDeliveryMock,
): PreviewCommandBackend;

export interface PreviewInstallOptions {
  scenario: PreviewScenarioName;
  /** The catalogue id the URL named, for fixtures that answer one scenario's own commands. */
  previewId?: string | null;
  /** Overrides the scenario's read delay; `null` keeps it. */
  delayMs: number | null;
  /** Keeps the real clock instead of anchoring it at `BASE_TIME_MS`. */
  liveClock: boolean;
  /** Adds the 30 Spaces of `fixtures/crowd.mjs`; defaults to `false`. */
  crowd?: boolean;
  /** A mockup world's own "not joined voice yet" moment (`ScenarioCatalogueEntry`'s own field); defaults to `false`. */
  voiceIdle?: boolean;
  /** The recovery world this entry starts from; absent means no old data. */
  salvage?: SalvageWorld;
  /** The approver's T49 comparison state the fixture starts its next approval in. */
  pairingApproval?: "waiting" | "confirmed";
  /** The shown `hubjoin:` code state this device starts in. */
  pairingInvitation?: "shown" | "connecting";
}

/** Installs the mocked backend in the page; answers the scenario's default route. */
export function installPreviewBackend(options: PreviewInstallOptions): {
  defaultRoute: string | null;
};

/** One catalogue entry (hub-rebuild-plan.md 6.3): a world plus what makes it this specific scenario. */
export interface ScenarioCatalogueEntry {
  readonly id: string;
  readonly world: PreviewScenarioName;
  /** The `scenarios/*.mjs` module this entry came from (e.g. `"spaces"`); absent for a bare world name. */
  readonly module?: string;
  readonly route?: string;
  /** Adds the 30 Spaces of `fixtures/crowd.mjs` (`buildPreviewWorld`'s `crowd` option), for scale scenarios. */
  readonly crowd?: boolean;
  /** A mockup world's own "not joined voice yet" moment (`buildPreviewWorld`'s `voiceIdle` option): the local device stays out of its voice channel, which shows its `MockupExperience`'s own `idleVoiceRoster` instead of the usual connected one. */
  readonly voiceIdle?: boolean;
  /** The recovery world this entry starts from (`salvage-backend.mjs`); absent means no old data. */
  readonly salvage?: SalvageWorld;
  /** The approver's T49 comparison state the fixture starts its next approval in. */
  readonly pairingApproval?: "waiting" | "confirmed";
  /** The shown `hubjoin:` code state this device starts in. */
  readonly pairingInvitation?: "shown" | "connecting";
  /** The steps `run()` performs by default, unless `?run=` names one of `runs` instead. */
  readonly steps?: readonly PreviewStep[];
  readonly runs?: Readonly<Record<string, readonly PreviewStep[]>>;
  readonly viewports?: readonly string[];
}

/** Every catalogue entry across every owner module, keyed by id. */
export const SCENARIO_CATALOGUE: Readonly<Record<string, ScenarioCatalogueEntry>>;

/** The package id owning each `scenarios/*.mjs` module (for `--scenario package:<id>`). */
export const SCENARIO_MODULE_OWNERS: Readonly<Record<string, string>>;

/** Every catalogue id whose module `SCENARIO_MODULE_OWNERS` assigns to `packageId`. */
export function catalogueIdsForPackage(packageId: string): string[];

/**
 * `name` resolved against the catalogue first, then against the nine
 * committed worlds (falling back to `"default"`); a bare world name comes
 * back as `{ id: world, world }` with every optional field absent, which is
 * a valid (if minimal) `ScenarioCatalogueEntry`.
 */
export function resolveCatalogueScenario(name: string | null): ScenarioCatalogueEntry;

/** Named scripts `resume_device_pairing` steps a joiner pairing session through; see pairing-backend.mjs. */
export const PAIRING_SCRIPT_NAMES: readonly string[];

/** A joiner-side device pairing mock: `start_device_pairing`, `resume_device_pairing`, `cancel_device_pairing`. */
export interface PairingBackend extends PreviewCommandBackend {
  /** Which script the next `start_device_pairing` plays (`PAIRING_SCRIPT_NAMES`); default `"default"`. */
  setNextPairingScript(name: string): void;
}

export function createPairingBackend(): PairingBackend;

/** One concept mockup's world content (fixtures/mockups.mjs), the shape `MOCKUP_EXPERIENCES[expKey]` -- opaque fields past what `previewBackend.ts` itself reads. */
export interface MockupExperience {
  readonly spaces: readonly unknown[];
  readonly contacts: readonly { accountId: string }[];
  readonly activeSpaceKey: string;
  readonly chatChannelKey: string;
  readonly voiceChannelKey: string;
  /** Space key to its device-local artwork place; a key absent here keeps the store's own default generated place. */
  readonly places: Readonly<Record<string, PlaceRef>>;
  /** Every one of this experience's Space keys, top to bottom exactly as the mockup's own switcher/rail/door column shows them. */
  readonly switcherOrder: readonly string[];
  /** This mockup's own name for the local viewer (its own "you"), overriding the generic preview profile's display name. */
  readonly localDisplayName?: string;
  /** How long ago (minutes) the local viewer joined the experience's voice channel, in its own plain join order relative to the other participants. */
  readonly localSinceMinutes?: number;
  readonly voiceIdle?: boolean;
  /** Whether the mockup's own voice panel shows push-to-talk on for the local viewer; absent or `false` otherwise. */
  readonly localPushToTalk?: boolean;
  /** The mockup's own chosen input device id, when it names a specific one. */
  readonly localInputDeviceId?: string;
  /**
   * The voice channel's own roster for this experience's "not joined voice
   * yet" moment (`buildPreviewWorld`'s `voiceIdle` option), as `[personKey,
   * sinceMinutes]` pairs in the mockup's own plain join order; replaces the
   * channel's usual connected roster instead of adding to it, and the local
   * device does not join. Absent for an experience with no such moment.
   */
  readonly idleVoiceRoster?: readonly (readonly [string, number])[];
}

/** Every `mockup-<exp>` world's own content, by experience key. */
export const MOCKUP_EXPERIENCES: Readonly<Record<string, MockupExperience>>;
export const MOCKUP_EXPERIENCE_KEYS: readonly string[];

/** The fixtures' ids by readable key. */
export const previewIds: {
  readonly localAccountId: string;
  readonly localDeviceId: string;
  account(personKey: string): string;
  space(spaceKey: string): string;
  channel(spaceKey: string, channelKey: string): string;
  category(spaceKey: string, categoryKey: string): string;
  role(spaceKey: string, roleKey: string): string;
};
