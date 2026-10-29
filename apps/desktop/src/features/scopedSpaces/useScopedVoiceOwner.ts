// The shell-level owner of Space voice (plan slice V9), mounted by
// `DesktopShell` so a voice session and its push-to-talk key keep working on
// every route, not only while the Spaces view is open. Per account it
// activates `scopedVoiceStore` and the people's volumes on this device
// (`scopedVoicePeerVolumes.ts`, read once), subscribes to both voice events
// and reads the voice state and speaking set once the subscriptions stand:
// `scoped-voice-changed` `state` reads the state again, `links` refreshes
// the local channel's cached participants (their link states), and
// `scoped-voice-speaking` replaces the speaking set. It also runs the
// push-to-talk controller (`scopedVoicePushToTalk.ts`) against the window
// and the global-shortcut plugin while this device is in a voice channel
// or a DM call with push-to-talk on (the gate is the device's, so a call is
// silent until the key is held, as a voice channel is).
//
// `createScopedVoiceOwner` takes its listeners the way
// `createScopedInvalidationOwner` does, so its start, stop and event
// routing are testable without the Tauri event system.

import { useScopedCallMedia } from "./scopedCallMedia";
import { useEffect, useRef } from "react";

import {
  registerGlobalShortcut,
  unregisterGlobalShortcut,
} from "../../bridge/globalShortcutBridge";
import {
  listenForScopedVoiceChanges,
  listenForScopedVoiceSpeaking,
  scopedVoicePeerVolumes,
  type ScopedVoiceChangedEvent,
  type ScopedVoicePeerVolume,
  type ScopedVoiceSpeakers,
} from "../../bridge/scopedVoiceBridge";

import { dmCallHasControls } from "../messages/calls/dmCallModel";
import { useDmCallStore } from "../messages/calls/dmCallStore";

import { scopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  refreshScopedVoiceSpeakers,
  refreshScopedVoiceState,
  sendScopedVoiceTransmit,
} from "./scopedVoiceActions";
import {
  readScopedVoiceShortcutPreference,
  type ScopedVoiceShortcutPreference,
} from "./scopedVoiceKeyBinding";
import { refreshCachedScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import {
  loadScopedVoicePeerVolumes,
  scopedVoicePeerVolumesStore,
  type ScopedVoicePeerVolumesStore,
} from "./scopedVoicePeerVolumes";
import { createScopedVoicePushToTalk, type ScopedVoicePushToTalk } from "./scopedVoicePushToTalk";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { scopedVoiceStore, useScopedVoiceStore, type ScopedVoiceStore } from "./scopedVoiceStore";

export interface ScopedVoiceOwnerDependencies {
  store: ScopedVoiceStore;
  queryStore: ScopedSpaceQueryStore;
  /** How loud each person plays on this device. */
  volumes: ScopedVoicePeerVolumesStore;
  listenChanges(onChanged: (event: ScopedVoiceChangedEvent) => void): Promise<() => void>;
  listenSpeaking(onSpeaking: (speakers: ScopedVoiceSpeakers) => void): Promise<() => void>;
  readShortcut(): ScopedVoiceShortcutPreference;
  readVolumes(): Promise<ScopedVoicePeerVolume[]>;
}

export interface ScopedVoiceOwner {
  start(accountId: string): void;
  stop(): void;
}

const productionDependencies: ScopedVoiceOwnerDependencies = {
  store: scopedVoiceStore,
  queryStore: scopedSpaceQueryStore,
  volumes: scopedVoicePeerVolumesStore,
  listenChanges: listenForScopedVoiceChanges,
  listenSpeaking: listenForScopedVoiceSpeaking,
  readShortcut: () => readScopedVoiceShortcutPreference(),
  readVolumes: scopedVoicePeerVolumes,
};

export function createScopedVoiceOwner(
  dependencies: ScopedVoiceOwnerDependencies = productionDependencies,
): ScopedVoiceOwner {
  let unlisteners: (() => void)[] = [];
  let generation = 0;

  function stop() {
    generation += 1;
    for (const unlisten of unlisteners) unlisten();
    unlisteners = [];
  }

  function handleChanged(event: ScopedVoiceChangedEvent) {
    const { store, queryStore } = dependencies;
    if (event.kind === "state") {
      void refreshScopedVoiceState(store);
      return;
    }
    const channel = store.getState().voice?.channel ?? null;
    if (channel !== null) {
      refreshCachedScopedVoiceParticipants(queryStore, channel.spaceId, channel.channelId);
    }
  }

  function start(accountId: string) {
    stop();
    const runGeneration = generation;
    const { store } = dependencies;
    store.getState().activateAccount(accountId, dependencies.readShortcut());
    dependencies.volumes.getState().activateAccount(accountId);
    void loadScopedVoicePeerVolumes(dependencies.volumes, dependencies.readVolumes);

    function keep(subscription: Promise<() => void>): Promise<void> {
      return subscription.then((unlisten) => {
        if (generation !== runGeneration) {
          unlisten();
          return;
        }
        unlisteners.push(unlisten);
      });
    }

    void Promise.allSettled([
      keep(
        dependencies.listenChanges((event) => {
          if (generation === runGeneration) handleChanged(event);
        }),
      ),
      keep(
        dependencies.listenSpeaking((speakers) => {
          if (generation === runGeneration) store.getState().setSpeakers(speakers);
        }),
      ),
    ]).then(() => {
      if (generation !== runGeneration) return;
      void refreshScopedVoiceState(store);
      void refreshScopedVoiceSpeakers(store);
    });
  }

  return { start, stop };
}

/** Mounts one voice owner and the push-to-talk controller for the calling component's lifetime, restarted per account. */
export function useScopedVoiceOwner(accountId: string): void {
  useScopedCallMedia();
  const ownerRef = useRef<ScopedVoiceOwner | null>(null);
  if (ownerRef.current === null) {
    ownerRef.current = createScopedVoiceOwner();
  }

  useEffect(() => {
    const owner = ownerRef.current;
    if (owner === null) return;
    owner.start(accountId);
    return () => owner.stop();
  }, [accountId]);

  useScopedVoicePushToTalkController();
}

/** The mounted push-to-talk controller, for the phone's on-screen button. */
let mountedPushToTalk: ScopedVoicePushToTalk | null = null;

/** The phone's push-to-talk button is held or let go (#30); nothing while push-to-talk is off. */
export function holdScreenPushToTalk(held: boolean): void {
  mountedPushToTalk?.screen(held);
}

function useScopedVoicePushToTalkController(): void {
  const pushToTalk = useScopedVoiceStore((state) => state.voice?.pushToTalk === true);
  const inVoiceChannel = useScopedVoiceStore((state) => state.voice?.channel != null);
  const inDmCall = useDmCallStore((state) => dmCallHasControls(state.state));
  const active = pushToTalk && (inVoiceChannel || inDmCall);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const controllerRef = useRef<ScopedVoicePushToTalk | null>(null);

  useEffect(() => {
    const controller = createScopedVoicePushToTalk({
      keyTarget: window,
      registerGlobal: registerGlobalShortcut,
      unregisterGlobal: unregisterGlobalShortcut,
      setTransmit: sendScopedVoiceTransmit,
      onGlobalStatus: (status) => scopedVoiceStore.getState().setGlobalShortcutStatus(status),
    });
    controllerRef.current = controller;
    mountedPushToTalk = controller;
    return () => {
      controller.dispose();
      controllerRef.current = null;
      if (mountedPushToTalk === controller) mountedPushToTalk = null;
    };
  }, []);

  useEffect(() => {
    controllerRef.current?.configure({
      active,
      binding: shortcut.binding,
      // A phone registers no system-wide key; its button and the window's keys remain.
      global: shortcut.global && !isMobileRuntime(),
    });
  }, [active, shortcut]);
}
