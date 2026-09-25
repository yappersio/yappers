// Types for index.mjs, the preview harness's public surface, so the
// dev-only preview entry and its tests type-check under the project's strict
// settings without `allowJs`.

import type { AppSnapshot } from "../../src/bridge/backend";

export type PreviewScenarioName =
  | "default"
  | "voice-connected"
  | "empty"
  | "new-space"
  | "loading"
  | "error"
  | "onboarding"
  | "offline"
  | "startup";

/** Every scenario with a one-line description. */
export const PREVIEW_SCENARIOS: Readonly<Record<PreviewScenarioName, string>>;
export const PREVIEW_SCENARIO_NAMES: readonly PreviewScenarioName[];

/** `name` when it names a scenario, else `"default"`. */
export function resolvePreviewScenario(name: string | null): PreviewScenarioName;

/** The fixtures' "now", where the preview's anchored clock starts. */
export const BASE_TIME_MS: number;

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
  readonly snapshot: AppSnapshot;
}

export function buildPreviewWorld(
  scenario: PreviewScenarioName,
  options?: { delayMs?: number },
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
  /** Moves the voice speaking set on one frame. */
  tick(): void;
}

export function createScopedBackend(world: PreviewWorld, host: PreviewHost): ScopedPreviewBackend;

export function createDirectMessageBackend(
  world: PreviewWorld,
  host: PreviewHost,
): PreviewCommandBackend;

export interface PreviewInstallOptions {
  scenario: PreviewScenarioName;
  /** Overrides the scenario's read delay; `null` keeps it. */
  delayMs: number | null;
  /** Keeps the real clock instead of anchoring it at `BASE_TIME_MS`. */
  liveClock: boolean;
}

/** Installs the mocked backend in the page; answers the scenario's default route. */
export function installPreviewBackend(options: PreviewInstallOptions): {
  defaultRoute: string | null;
};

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
