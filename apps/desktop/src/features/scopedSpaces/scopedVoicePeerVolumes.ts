// How loud each person plays on this device (test round 1, T12): the volumes
// the backend keeps per account, read once per account and changed from the
// participant menu (right-click on a voice participant). A volume is `0..=200`
// percent of the person's own level and a local mute; the backend applies it
// to every voice media, in a channel and in a call, the moment that person's
// link comes up, so it may be set for someone who is not in the call yet.
//
// A change shows at once -- the slider follows the hand -- and reaches the
// backend one request at a time per person: a slider dragged sends its values
// as they come but keeps only the newest of those that wait, and its release
// is always sent and always keeps the volume. A refusal puts the last volume
// the backend accepted back; a volume that plays but could not be saved
// (`scoped_storage_unavailable`) stays and says so.
//
// Every activation of an account gets its own number, as the voice store's do: an answer lands
// only while the activation it began under is still the store's, so a read or a refusal of
// account A cannot land after a switch A, B, A.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  MAX_VOICE_PEER_GAIN_PERCENT,
  scopedVoicePeerVolumes,
  scopedVoiceSetPeerVolume,
  type ScopedVoicePeerVolume,
} from "../../bridge/scopedVoiceBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

/** One person's volume on this device. */
export interface PeerVolume {
  /** `0..=200` percent of the person's own level. */
  gainPercent: number;
  muted: boolean;
}

/** What everyone plays at until a volume is set. */
export const DEFAULT_PEER_VOLUME: PeerVolume = { gainPercent: 100, muted: false };

/** How far one key press moves a person's volume, in percent (the desktop menu and the phone sheet). */
export const VOLUME_STEP_PERCENT = 5;

/** The backend refused because it could not keep the volume, which still plays. */
const NOT_KEPT_CODE = "scoped_storage_unavailable";

export function isDefaultPeerVolume(volume: PeerVolume): boolean {
  return volume.gainPercent === DEFAULT_PEER_VOLUME.gainPercent && !volume.muted;
}

export type ScopedVoicePeerVolumesStatus = "idle" | "loading" | "ready" | "error";

export interface ScopedVoicePeerVolumesState {
  accountId: string | null;
  /** Grows with every `activateAccount`, the same account again included. */
  activation: number;
  status: ScopedVoicePeerVolumesStatus;
  /** The volumes that differ from the default, by the person's account id. */
  volumes: Readonly<Record<string, PeerVolume>>;
  /** Why the last change to a person's volume did not hold, by account id. */
  failures: Readonly<Record<string, string>>;
  activateAccount(accountId: string): void;
  setStatus(status: ScopedVoicePeerVolumesStatus): void;
  replaceAll(volumes: readonly ScopedVoicePeerVolume[]): void;
  setVolume(peerAccountId: string, volume: PeerVolume): void;
  fail(peerAccountId: string, errorCode: string): void;
  clearFailure(peerAccountId: string): void;
}

export type ScopedVoicePeerVolumesStore = StoreApi<ScopedVoicePeerVolumesState>;

/** `volumes` with `volume` set for `peerAccountId`, a default volume dropped. */
function withVolume(
  volumes: Readonly<Record<string, PeerVolume>>,
  peerAccountId: string,
  volume: PeerVolume,
): Readonly<Record<string, PeerVolume>> {
  const { [peerAccountId]: _dropped, ...rest } = volumes;
  return isDefaultPeerVolume(volume) ? rest : { ...rest, [peerAccountId]: volume };
}

export function createScopedVoicePeerVolumesStore(): ScopedVoicePeerVolumesStore {
  return createStore<ScopedVoicePeerVolumesState>()((set) => ({
    accountId: null,
    activation: 0,
    status: "idle",
    volumes: {},
    failures: {},
    activateAccount: (accountId) =>
      set((state) => ({
        accountId,
        activation: state.activation + 1,
        status: "idle",
        volumes: {},
        failures: {},
      })),
    setStatus: (status) => set({ status }),
    replaceAll: (volumes) =>
      set({
        status: "ready",
        volumes: Object.fromEntries(
          volumes.map((volume) => [
            volume.accountId,
            { gainPercent: volume.gainPercent, muted: volume.muted },
          ]),
        ),
      }),
    setVolume: (peerAccountId, volume) =>
      set((state) => ({ volumes: withVolume(state.volumes, peerAccountId, volume) })),
    fail: (peerAccountId, errorCode) =>
      set((state) => ({ failures: { ...state.failures, [peerAccountId]: errorCode } })),
    clearFailure: (peerAccountId) =>
      set((state) => {
        const { [peerAccountId]: _dropped, ...failures } = state.failures;
        return { failures };
      }),
  }));
}

export const scopedVoicePeerVolumesStore = createScopedVoicePeerVolumesStore();

export function useScopedVoicePeerVolumesStore<Selected>(
  selector: (state: ScopedVoicePeerVolumesState) => Selected,
): Selected {
  return useStore(scopedVoicePeerVolumesStore, selector);
}

/** The volume of `peerAccountId` the store holds; the default for a person with none. */
export function usePeerVolume(peerAccountId: string): PeerVolume {
  return (
    useScopedVoicePeerVolumesStore((state) => state.volumes[peerAccountId]) ?? DEFAULT_PEER_VOLUME
  );
}

/**
 * Reads every volume for the active account; nothing lands once another activation, of any
 * account, has taken its place.
 */
export async function loadScopedVoicePeerVolumes(
  store: ScopedVoicePeerVolumesStore = scopedVoicePeerVolumesStore,
  read: () => Promise<ScopedVoicePeerVolume[]> = scopedVoicePeerVolumes,
): Promise<void> {
  const activation = store.getState().activation;
  store.getState().setStatus("loading");
  try {
    const volumes = await read();
    if (store.getState().activation !== activation) return;
    store.getState().replaceAll(volumes);
  } catch {
    if (store.getState().activation !== activation) return;
    store.getState().setStatus("error");
  }
}

/** A volume to send: the values, and whether they are kept across restarts. */
interface Outgoing {
  volume: PeerVolume;
  commit: boolean;
}

/** What is going on for one person's volume, for the activation in place when it began. */
interface Lane {
  activation: number;
  sending: boolean;
  waiting: Outgoing | null;
  /** The last volume the backend accepted. */
  accepted: PeerVolume;
}

export interface PeerVolumeSender {
  /** Shows `volume` for the person at once and sends it; `commit` keeps it. */
  set(peerAccountId: string, volume: PeerVolume, commit: boolean): void;
}

/** A sender over `store`, sending through `send` (see the file's doc). */
export function createPeerVolumeSender(
  store: ScopedVoicePeerVolumesStore = scopedVoicePeerVolumesStore,
  send: typeof scopedVoiceSetPeerVolume = (accountId, gainPercent, muted, commit) =>
    scopedVoiceSetPeerVolume(accountId, gainPercent, muted, commit),
): PeerVolumeSender {
  const lanes = new Map<string, Lane>();

  function laneOf(peerAccountId: string): Lane {
    const activation = store.getState().activation;
    let lane = lanes.get(peerAccountId);
    if (lane === undefined || lane.activation !== activation) {
      lane = {
        activation,
        sending: false,
        waiting: null,
        accepted: store.getState().volumes[peerAccountId] ?? DEFAULT_PEER_VOLUME,
      };
      lanes.set(peerAccountId, lane);
    }
    return lane;
  }

  async function run(peerAccountId: string, lane: Lane, outgoing: Outgoing): Promise<void> {
    const current = () => store.getState().activation === lane.activation;
    lane.sending = true;
    try {
      const { volume, commit } = outgoing;
      await send(peerAccountId, volume.gainPercent, volume.muted, commit);
      lane.accepted = volume;
      // A volume that is kept leaves no reason to say an earlier change was not.
      if (commit && current()) {
        store.getState().clearFailure(peerAccountId);
      }
    } catch (error) {
      if (current()) {
        const code = commandErrorCode(error);
        if (code === NOT_KEPT_CODE) {
          // It plays, and the person is told it will not last.
          lane.accepted = outgoing.volume;
        } else if (lane.waiting === null) {
          store.getState().setVolume(peerAccountId, lane.accepted);
        }
        store.getState().fail(peerAccountId, code);
      }
    } finally {
      lane.sending = false;
      const next = lane.waiting;
      lane.waiting = null;
      if (next !== null && current()) {
        void run(peerAccountId, lane, next);
      }
    }
  }

  return {
    set(peerAccountId, volume, commit) {
      // The lane remembers what the backend accepted last, before this change shows.
      const lane = laneOf(peerAccountId);
      const gainPercent = Math.round(volume.gainPercent);
      const clamped: PeerVolume = {
        gainPercent: Math.min(MAX_VOICE_PEER_GAIN_PERCENT, Math.max(0, gainPercent)),
        muted: volume.muted,
      };
      store.getState().clearFailure(peerAccountId);
      store.getState().setVolume(peerAccountId, clamped);
      if (lane.sending) {
        // Only the newest waits; a release is never replaced by a value of the drag.
        lane.waiting = { volume: clamped, commit: commit || lane.waiting?.commit === true };
        return;
      }
      void run(peerAccountId, lane, { volume: clamped, commit });
    },
  };
}

export const peerVolumeSender = createPeerVolumeSender();
