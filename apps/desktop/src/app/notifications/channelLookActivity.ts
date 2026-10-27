import { rememberBounded } from "./boundedMemory";
let version = 0;
const activity = new Map<string, { pending: number; version: number }>();
const listeners = new Set<() => void>();
export const channelLookVersion = () => version;
export function channelLookState(account: string, key: string) {
  return activity.get(`${account}:${key}`) ?? { pending: 0, version: 0 };
}
export function followChannelLooks(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function beginChannelLook(account: string, key: string) {
  const identity = `${account}:${key}`;
  const previous = channelLookState(account, key);
  rememberBounded(activity, identity, { ...previous, pending: previous.pending + 1 }, 512);
  return (observed: boolean) => {
    const held = channelLookState(account, key);
    rememberBounded(
      activity,
      identity,
      { pending: Math.max(0, held.pending - 1), version: observed ? ++version : held.version },
      512,
    );
    for (const listener of listeners) listener();
  };
}
