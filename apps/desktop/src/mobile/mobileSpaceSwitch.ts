import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { activeMobileKit, type MobileSpaceSwitchContext } from "../shared/theme/mobileKit";
import { holdAmbient } from "../shared/ui/motion/ambientPolicy";
import { mobileHaptic } from "./mobileHaptic";
import { mobileReducedMotion } from "./mobileSpring";

/** The longest a kit's switch may hold its layer (ms), whatever its promise does. */
const SWITCH_LIMIT_MS = 1_200;
let active: (() => void) | null = null;
let generation = 0;

/** The kit's cover and the ordinary route slide never play together. */
export function mobileSpaceSwitchActive() { return active !== null; }

/**
 * Plays the applied kit's Space switch over the shell, navigating at its `coverAt`; returns false
 * (and does nothing) when the kit has none or motion is reduced, so the caller navigates plainly.
 */
export function playMobileSpaceSwitch(to: MobileSpaceSwitchContext["to"], origin: DOMRect | null,
  route: string, navigate: () => void): boolean {
  const current = ++generation;
  active?.();
  const kit = activeMobileKit();
  if (kit.spaceSwitch === undefined || mobileReducedMotion()) return false;
  const layer = document.createElement("div");
  layer.className = "mobile-space-switch";
  layer.setAttribute("aria-hidden", "true");
  document.body.append(layer);
  const release = holdAmbient();
  mobileHaptic(kit.haptics?.switch ?? "toggle");
  let finished = false;
  const look = appliedAppearanceStore.getState().effective.look;
  const unsubscribe = appliedAppearanceStore.subscribe(({ effective }) => {
    if (effective.look !== look || effective.motion === "reduced") finish();
  });
  const finish = () => {
    if (finished) return;
    finished = true;
    unsubscribe();
    if (active === finish) active = null;
    window.clearTimeout(limit);
    layer.remove();
    release();
  };
  active = finish;
  const limit = window.setTimeout(finish, SWITCH_LIMIT_MS);
  // The destination has arrived once the route deck shows its path (MobileRouteDeck's event).
  const arrived = new Promise<void>((resolve) => {
    const onRoute = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== route) return;
      window.removeEventListener("hub:mobile-route", onRoute);
      requestAnimationFrame(() => resolve());
    };
    window.addEventListener("hub:mobile-route", onRoute);
    window.setTimeout(() => { window.removeEventListener("hub:mobile-route", onRoute); resolve(); }, SWITCH_LIMIT_MS - 200);
  });
  try {
    const run = kit.spaceSwitch({ layer, to, origin, arrived });
    window.setTimeout(() => { if (current === generation) navigate(); }, Math.max(0, run.coverAt));
    void run.done.catch(() => undefined).finally(finish);
  } catch {
    finish();
    navigate();
  }
  return true;
}
