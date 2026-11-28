// The app-wide received-poke effect: one live listener, a short shake on the
// shell root (a glow under reduced motion), a mobile haptic, and a toast when
// no conversation with that friend is open. It never focuses or notifies the OS.
import { useEffect, useRef } from "react";

import { toast } from "../../shared/ui/overlay/toast";
import { mobileHaptic } from "../../mobile/mobileHaptic";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { friendName } from "../people/personName";
import { useI18n } from "../../i18n/I18nProvider";
import {
  pokeFlashKind,
} from "./pokeModel";
import { subscribeReceivedPokes, watchDmPokes } from "./pokeInbox";

const FLASH_MS = 400;
const flashTimers = new WeakMap<HTMLElement, ReturnType<typeof setTimeout>>();

function reducedMotion(): boolean {
  return (
    document.documentElement.dataset.hubMotion === "reduced" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export const POKE_FLASH_SELECTOR = '[data-scope="shell"][data-part="layout"]';

export function flashShell(kind: "shake" | "glow", target?: HTMLElement): () => void {
  const shell =
    target ??
    document.querySelector<HTMLElement>(POKE_FLASH_SELECTOR) ??
    document.body;
  const previous = flashTimers.get(shell);
  if (previous !== undefined) clearTimeout(previous);
  shell.removeAttribute("data-poke-flash");
  // Reading forces the removed attribute to commit, so a second poke restarts
  // the same animation instead of being ignored.
  void shell.offsetWidth;
  shell.dataset.pokeFlash = kind;
  const timer = setTimeout(() => {
    flashTimers.delete(shell);
    shell.removeAttribute("data-poke-flash");
  }, FLASH_MS);
  flashTimers.set(shell, timer);
  return () => {
    if (flashTimers.get(shell) === timer) {
      clearTimeout(timer);
      flashTimers.delete(shell);
      shell.removeAttribute("data-poke-flash");
    }
  };
}

function openConversation(peerAccountId: string): boolean {
  return document.querySelector(`[data-dm-peer="${peerAccountId}"]`) !== null;
}

export function PokeOwner({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const stopFlash = useRef<(() => void) | null>(null);
  useEffect(() => watchDmPokes(), []);
  useEffect(() => {
    const unsubscribe = subscribeReceivedPokes((poke) => {
      stopFlash.current?.();
      stopFlash.current = flashShell(pokeFlashKind(reducedMotion()));
      mobileHaptic("toggle");
      const peer = poke.peerAccountId;
      if (peer !== null && openConversation(peer)) return;
      if (peer === null) return;
      const load = canonicalStore.getState().loadState;
      const contact =
        load.kind === "ready" && load.snapshot.account.state === "ready"
          ? load.snapshot.account.contacts.find((item) => item.accountId === peer) ?? null
          : null;
      toast.show({
        tone: "info",
        title: messages.messages.pokes.received(
          contact === null ? messages.common.unknownPeer : friendName(contact, messages),
        ),
        owner: "messages",
      });
    });
    return () => {
      unsubscribe();
      stopFlash.current?.();
      stopFlash.current = null;
    };
  }, [accountId, messages]);
  return null;
}
