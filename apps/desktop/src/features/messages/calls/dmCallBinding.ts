import { dmCallState } from "../../../bridge/dmCallsBridge";
import { nextDmCallGeneration, type DmCallStore } from "./dmCallStore";

/** An idle UI may not know its transport attachment yet. Resolve it under the
 * captured activation before any mutation; never infer it from an account id. */
export async function resolveDmCallOwner(store: DmCallStore, current: () => boolean) {
  if (!current()) return null;
  let owner = store.getState().state.owner;
  if (owner === null) {
    const generation = nextDmCallGeneration();
    const state = await dmCallState();
    if (!current()) return null;
    owner = state.owner;
    if (owner !== null && store.getState().acceptsOwner(owner)) store.getState().applyState(generation, state);
  }
  if (owner === null || !store.getState().acceptsOwner(owner)) throw { code: "dm_call_network_unavailable" };
  return owner;
}
