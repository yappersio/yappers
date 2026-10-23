/** Private visual state; carries no message, peer, authority or persisted data. */
export interface LogoMotionState { typing: boolean; settling: boolean; notifyEpoch: number; notifying: boolean; reduced: boolean; hidden: boolean; }
export type LogoMotionEvent =
  | { kind: "reset" } | { kind: "input" } | { kind: "settle" } | { kind: "iteration" }
  | { kind: "notify" } | { kind: "notify-finished"; epoch: number }
  | { kind: "reduced"; value: boolean } | { kind: "hidden"; value: boolean };
export const LOGO_TYPING_SETTLE_MS = 1_200;
export const INITIAL_LOGO_MOTION: LogoMotionState = { typing: false, settling: false, notifyEpoch: 0, notifying: false, reduced: false, hidden: false };
/** The same state object when nothing changed, so a key press while typing renders nothing. */
export function logoMotion(state: LogoMotionState, event: LogoMotionEvent): LogoMotionState {
  const next = nextLogoMotion(state, event);
  return (Object.keys(next) as (keyof LogoMotionState)[]).every((key) => next[key] === state[key]) ? state : next;
}

function nextLogoMotion(state: LogoMotionState, event: LogoMotionEvent): LogoMotionState {
  switch (event.kind) {
    case "reset": return { ...INITIAL_LOGO_MOTION, reduced: state.reduced, hidden: state.hidden, notifyEpoch: state.notifyEpoch + 1 };
    case "input": return { ...state, typing: true, settling: false };
    case "settle": return state.reduced ? { ...state, typing: false, settling: false } : { ...state, settling: state.typing };
    case "iteration": return state.settling ? { ...state, typing: false, settling: false } : state;
    case "notify": return state.hidden || state.reduced ? state : { ...state, notifying: true, notifyEpoch: state.notifyEpoch + 1 };
    case "notify-finished": return event.epoch === state.notifyEpoch ? { ...state, notifying: false } : state;
    case "hidden": return { ...state, hidden: event.value };
    case "reduced": return { ...state, reduced: event.value, notifying: event.value ? false : state.notifying, typing: event.value ? false : state.typing, settling: event.value ? false : state.settling };
  }
}
