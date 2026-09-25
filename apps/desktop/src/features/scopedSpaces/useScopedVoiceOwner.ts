// The shell-level owner of Space voice (plan slice V9), mounted by
// `DesktopShell` so a voice session and its push-to-talk key keep working on
// every route, not only while the Spaces view is open. Per account it
// activates `scopedVoiceStore`, subscribes to both voice events and reads
// the voice state and speaking set once the subscriptions stand:
// `scoped-voice-changed` `state` reads the state again, `links` refreshes
// the local channel's cached participants (their link states), and
// `scoped-voice-speaking` replaces the speaking set. It also runs the
// push-to-talk controller (`scopedVoicePushToTalk.ts`) against the window
// and the global-shortcut plugin while this device is in a voice channel
// with push-to-talk on.
//
// `createScopedVoiceOwner` takes its listeners the way
// `createScopedInvalidationOwner` does, so its start, stop and event
// routing are testable without the Tauri event system.

import { useEffect, useRef } from "react";

import {
  registerGlobalShortcut,
  unregisterGlobalShortcut,
} from "../../bridge/globalShortcutBridge";
import {
  listenForScopedVoiceChanges,
  listenForScopedVoiceSpeaking,
  type ScopedVoiceChangedEvent,
  type ScopedVoiceSpeakers,
} from "../../bridge/scopedVoiceBridge";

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
import { createScopedVoicePushToTalk, type ScopedVoicePushToTalk } from "./scopedVoicePushToTalk";
import { scopedVoiceStore, useScopedVoiceStore, type ScopedVoiceStore } from "./scopedVoiceStore";

export interface ScopedVoiceOwnerDependencies {
  store: ScopedVoiceStore;
  queryStore: ScopedSpaceQueryStore;
  listenChanges(onChanged: (event: ScopedVoiceChangedEvent) => void): Promise<() => void>;
  listenSpeaking(onSpeaking: (speakers: ScopedVoiceSpeakers) => void): Promise<() => void>;
  readShortcut(): ScopedVoiceShortcutPreference;
}

export interface ScopedVoiceOwner {
  start(accountId: string): void;
  stop(): void;
}

const productionDependencies: ScopedVoiceOwnerDependencies = {
  store: scopedVoiceStore,
  queryStore: scopedSpaceQueryStore,
  listenChanges: listenForScopedVoiceChanges,
  listenSpeaking: listenForScopedVoiceSpeaking,
  readShortcut: () => readScopedVoiceShortcutPreference(),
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

function useScopedVoicePushToTalkController(): void {
  const active = useScopedVoiceStore(
    (state) => state.voice !== null && state.voice.channel !== null && state.voice.pushToTalk,
  );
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
    return () => {
      controller.dispose();
      controllerRef.current = null;
    };
  }, []);

  useEffect(() => {
    controllerRef.current?.configure({
      active,
      binding: shortcut.binding,
      global: shortcut.global,
    });
  }, [active, shortcut]);
}
