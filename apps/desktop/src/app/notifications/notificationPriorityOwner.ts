// Unlinked B2 preparation. The eventual native adapter must agree on this request
// shape before mounting this owner; this module invokes no command by itself.
// Only explicit device preferences travel here. Membership defaults, mentions,
// recent view/send/admission and mirror priorities remain owned by the backend.
import { nativeSessionKey, type NativeSessionBinding } from "../../bridge/sessionBinding";
import { MAX_CHOSEN_LEVELS, type NotificationLevelsStore } from "./notificationLevels";
import {
  activeMutedChannels,
  activeMutedSpaces,
  MAX_MUTED_CHANNELS,
  MAX_MUTED_SPACES,
  type NotificationPreferencesStore,
} from "./notificationPreferences";

type ExplicitLevel = "all" | "mentions";
type Choice = { spaceId: string; level: ExplicitLevel };
type Channel = { spaceId: string; channelId: string };
interface DevicePriorityPreferences {
  choices: Choice[];
  mutedSpaces: string[];
  mutedChannels: Channel[];
}

/** A proposed local adapter contract, not a registered native command or wire body. */
export type NotificationPriorityRequest = {
  binding: NativeSessionBinding;
  update:
    | ({ kind: "snapshot" } & DevicePriorityPreferences)
    | {
      kind: "delta";
      choices: { spaceId: string; level: ExplicitLevel | null }[];
      mutedSpaces: { spaceId: string; muted: boolean }[];
      mutedChannels: (Channel & { muted: boolean })[];
    };
};

export interface NotificationPriorityOwnerDependencies {
  binding(): NativeSessionBinding | null;
  subscribeBinding(changed: () => void): () => void;
  levels: Pick<NotificationLevelsStore, "getState" | "subscribe">;
  preferences: Pick<NotificationPreferencesStore, "getState" | "subscribe">;
  send(request: NotificationPriorityRequest): Promise<void>;
  onFailure?(error: unknown): void;
}

const ID = /^[0-9a-f]{64}$/u;
const channelKey = (channel: Channel): string => `${channel.spaceId}/${channel.channelId}`;

function currentPreferences(deps: NotificationPriorityOwnerDependencies): DevicePriorityPreferences {
  const preferences = deps.preferences.getState().preferences;
  // Never call spaceNotificationLevel here: its unknown-count "all" fallback
  // must not become an explicit override of the backend's >=100 member default.
  const choices: Choice[] = Object.entries(deps.levels.getState().levels)
    .slice(0, MAX_CHOSEN_LEVELS)
    .filter(([spaceId, level]) => ID.test(spaceId) && (level === "all" || level === "mentions"))
    .map(([spaceId, level]) => ({ spaceId, level }))
    .sort((left, right) => left.spaceId.localeCompare(right.spaceId));
  const mutedSpaces = [...new Set(activeMutedSpaces(preferences, Date.now()).slice(0, MAX_MUTED_SPACES).filter(id => ID.test(id)))].sort();
  const mutedChannels = [...new Set(activeMutedChannels(preferences, Date.now()).slice(0, MAX_MUTED_CHANNELS))]
    .flatMap(key => {
      const [spaceId, channelId, extra] = key.split("/");
      return extra === undefined && typeof spaceId === "string" && typeof channelId === "string" && ID.test(spaceId) && ID.test(channelId)
        ? [{ spaceId, channelId }] : [];
    })
    .sort((left, right) => channelKey(left).localeCompare(channelKey(right)));
  return { choices, mutedSpaces, mutedChannels };
}

function differences(before: DevicePriorityPreferences, after: DevicePriorityPreferences): NotificationPriorityRequest["update"] | null {
  const oldChoices = new Map(before.choices.map(choice => [choice.spaceId, choice.level]));
  const newChoices = new Map(after.choices.map(choice => [choice.spaceId, choice.level]));
  const choices = [...new Set([...oldChoices.keys(), ...newChoices.keys()])]
    .sort()
    .filter(spaceId => oldChoices.get(spaceId) !== newChoices.get(spaceId))
    .map(spaceId => ({ spaceId, level: newChoices.get(spaceId) ?? null }));
  const oldSpaces = new Set(before.mutedSpaces);
  const newSpaces = new Set(after.mutedSpaces);
  const mutedSpaces = [...new Set([...oldSpaces, ...newSpaces])].sort()
    .filter(spaceId => oldSpaces.has(spaceId) !== newSpaces.has(spaceId))
    .map(spaceId => ({ spaceId, muted: newSpaces.has(spaceId) }));
  const oldChannels = new Map(before.mutedChannels.map(channel => [channelKey(channel), channel]));
  const newChannels = new Map(after.mutedChannels.map(channel => [channelKey(channel), channel]));
  const mutedChannels = [...new Set([...oldChannels.keys(), ...newChannels.keys()])].sort()
    .filter(key => oldChannels.has(key) !== newChannels.has(key))
    .map(key => ({ ...(newChannels.get(key) ?? oldChannels.get(key))!, muted: newChannels.has(key) }));
  if (choices.length === 0 && mutedSpaces.length === 0 && mutedChannels.length === 0) return null;
  // A replacement can remove every old row and add every new row. If a delta
  // would exceed the existing document bounds, one bounded snapshot replaces it.
  if (choices.length > MAX_CHOSEN_LEVELS || mutedSpaces.length > MAX_MUTED_SPACES || mutedChannels.length > MAX_MUTED_CHANNELS) {
    return { kind: "snapshot", ...after };
  }
  return { kind: "delta", choices, mutedSpaces, mutedChannels };
}

/** Event-driven, one in-flight send; latest changes coalesce without retry timers. */
export function createNotificationPriorityOwner(deps: NotificationPriorityOwnerDependencies) {
  let active = false;
  let generation = 0;
  let key: string | null = null;
  let acknowledged: DevicePriorityPreferences | null = null;
  let changed = false;
  let scheduled = false;
  let inFlight = false;
  let unsubscribe: (() => void)[] = [];

  function schedule() {
    changed = true;
    if (!active || scheduled || inFlight) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      if (active) void flush();
    });
  }

  async function flush() {
    if (!active || inFlight) return;
    changed = false;
    const binding = deps.binding();
    const nextKey = binding === null ? null : nativeSessionKey(binding);
    if (nextKey !== key) {
      key = nextKey;
      generation += 1;
      acknowledged = null;
    }
    if (binding === null) return;
    const mine = generation;
    const desired = currentPreferences(deps);
    const update = acknowledged === null ? { kind: "snapshot" as const, ...desired } : differences(acknowledged, desired);
    if (update === null) return;
    inFlight = true;
    const stillCurrent = () => {
      const current = deps.binding();
      return active && generation === mine && current !== null && nativeSessionKey(current) === nextKey;
    };
    try {
      await deps.send({ binding: { ...binding }, update });
      if (stillCurrent()) acknowledged = desired;
    } catch (error) {
      // A failed write leaves the receiver's state unknown. Only a subsequent
      // real event sends a fresh snapshot; no failure-triggered retry loop runs.
      if (stillCurrent()) {
        acknowledged = null;
        deps.onFailure?.(error);
      }
    } finally {
      inFlight = false;
      if (active && changed) schedule();
    }
  }

  return {
    start() {
      if (active) return;
      active = true;
      generation += 1;
      key = null;
      acknowledged = null;
      unsubscribe = [deps.subscribeBinding(schedule), deps.levels.subscribe(schedule), deps.preferences.subscribe(schedule)];
      schedule();
    },
    stop() {
      active = false;
      generation += 1;
      unsubscribe.forEach(stop => stop());
      unsubscribe = [];
      changed = false;
      acknowledged = null;
      key = null;
    },
  };
}
