// The Poke action's gate and the window's effect, as pure decisions. The
// receiver's mute is deliberately unknowable to the sender; it only stops
// delivery.
import type { ContactSnapshot } from "../../bridge/contactsBridge";

export type PokeReason =
  | "self_off"
  | "not_friend"
  | "peer_off"
  | "offline"
  | "muted"
  | "cooldown";

export type PokeGate =
  | { allowed: true }
  | { allowed: false; reason: PokeReason };

export function pokeGate(input: {
  contact: ContactSnapshot | null;
  selfAcceptsPokes: boolean;
  online: boolean;
  muted: boolean;
  cooldownMs: number;
}): PokeGate {
  if (!input.selfAcceptsPokes) {
    return { allowed: false, reason: "self_off" };
  }
  if (input.contact === null || input.contact.state !== "accepted") {
    return { allowed: false, reason: "not_friend" };
  }
  if (input.contact.profile?.acceptsPokes !== true) {
    return { allowed: false, reason: "peer_off" };
  }
  if (!input.online) return { allowed: false, reason: "offline" };
  if (input.muted) return { allowed: false, reason: "muted" };
  if (input.cooldownMs > 0) return { allowed: false, reason: "cooldown" };
  return { allowed: true };
}

export interface PokeReasonCopy {
  selfOff: string;
  peerOff(name: string): string;
  offline: string;
  muted(name: string): string;
  wait(seconds: number): string;
  unavailable: string;
}

export function pokeReasonMessage(
  copy: PokeReasonCopy,
  gate: PokeGate,
  name: string,
  cooldownMs: number,
): string | null {
  if (gate.allowed) return null;
  switch (gate.reason) {
    case "self_off":
      return copy.selfOff;
    case "peer_off":
      return copy.peerOff(name);
    case "offline":
      return copy.offline;
    case "muted":
      return copy.muted(name);
    case "cooldown":
      return copy.wait(pokeCooldownSeconds(cooldownMs));
    default:
      return copy.unavailable;
  }
}

export const POKE_COMMAND = "/poke";

export function isPokeCommand(draft: string): boolean {
  return draft.trim().toLowerCase() === POKE_COMMAND;
}

/** Whether the poke effect shakes or, under reduced motion, only glows. */
export function pokeFlashKind(reduced: boolean): "shake" | "glow" {
  return reduced ? "glow" : "shake";
}

export function pokeCooldownSeconds(remainingMs: number): number {
  return Math.max(0, Math.ceil(remainingMs / 1_000));
}
