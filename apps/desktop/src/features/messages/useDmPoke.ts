// One conversation's Poke gate and actions. The backend owns the authoritative
// gate; this hook mirrors it for the menu and `/poke`, then sends.
import { useCallback, useEffect, useState } from "react";

import {
  getDmPokeState,
  sendDmPoke,
  setDmPokeMuted,
  type DmPokeOutcome,
  type DmPokeState,
} from "../../bridge/dmPokeBridge";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  pokeCooldownKey,
  pokeCooldownRemainingMs,
  startPokeCooldown,
  usePokeCooldown,
} from "./pokeCooldown";
import { pokeGate, type PokeGate } from "./pokeModel";

export function useDmPoke(accountId: string, peerAccountId: string) {
  const contact = useCanonicalStore((state) => {
    const load = state.loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return null;
    const account = load.snapshot.account;
    if (account.accountId !== accountId) return null;
    return account.contacts.find((item) => item.accountId === peerAccountId) ?? null;
  });
  const presenceOf = usePersonPresenceLookup(accountId);
  const presence = presenceOf(peerAccountId).presence;
  const presenceOnline = presence?.state === "online" && !presence.hidden;
  const selfAcceptsPokes = useCanonicalStore((state) => {
    const load = state.loadState;
    if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return false;
    const account = load.snapshot.account;
    return account.accountId === accountId && account.profile?.acceptsPokes === true;
  });
  const key = pokeCooldownKey(accountId, peerAccountId);
  const localCooldown = usePokeCooldown(key);
  const [remote, setRemote] = useState<DmPokeState | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await getDmPokeState(peerAccountId);
      setRemote(next);
      if (next.cooldownMs > 0) {
        const remaining = pokeCooldownRemainingMs(key);
        if (remaining === 0) startPokeCooldown(key, undefined, next.cooldownMs);
      }
      return next;
    } catch {
      setRemote(null);
      return null;
    }
  }, [key, peerAccountId]);

  useEffect(() => {
    if (contact?.state !== "accepted") {
      setRemote(null);
      return;
    }
    void refresh();
  }, [contact?.state, contact?.profile?.acceptsPokes, presenceOnline, refresh]);

  // The remote reading seeds the local countdown; the local one ticks it down.
  const cooldownMs = localCooldown;
  // `online` is the backend's live pooled connection, exactly what a send needs.
  const online = remote?.online === true;
  const gate: PokeGate = pokeGate({
    contact,
    selfAcceptsPokes,
    online,
    muted: remote?.muted ?? false,
    cooldownMs,
  });

  const send = useCallback(async (): Promise<DmPokeOutcome | "blocked"> => {
    if (!gate.allowed) return "blocked";
    try {
      const response = await sendDmPoke(peerAccountId);
      if (response.outcome === "written" || response.outcome === "cooldown") {
        startPokeCooldown(key);
      }
      if (response.outcome !== "written") await refresh();
      return response.outcome;
    } catch {
      return "no_live_connection";
    }
  }, [gate.allowed, key, peerAccountId, refresh]);

  const toggleMute = useCallback(async (): Promise<boolean> => {
    const next = !(remote?.muted ?? false);
    try {
      const state = await setDmPokeMuted(peerAccountId, next);
      setRemote(state);
      return state.muted;
    } catch {
      return remote?.muted ?? false;
    }
  }, [peerAccountId, remote?.muted]);

  return {
    contact,
    online,
    muted: remote?.muted ?? false,
    cooldownMs,
    gate,
    send,
    toggleMute,
    refresh,
  };
}

export type DmPokeController = ReturnType<typeof useDmPoke>;
